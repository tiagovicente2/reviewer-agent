use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct CommandResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

impl CommandResult {
    pub fn is_success(&self) -> bool {
        self.exit_code == 0
    }
}

pub fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn path_separator() -> char {
    if cfg!(windows) {
        ';'
    } else {
        ':'
    }
}

pub fn build_command_path() -> String {
    let home = home_dir();
    let sep = path_separator();
    let current = env::var("PATH").unwrap_or_default();
    let mut entries = Vec::new();
    for entry in current.split(sep) {
        let trimmed = entry.trim();
        if !trimmed.is_empty() && !entries.iter().any(|e: &String| e == trimmed) {
            entries.push(trimmed.to_string());
        }
    }

    #[cfg(not(windows))]
    let fallbacks: Vec<PathBuf> = vec![
        home.join(".local/bin"),
        home.join("bin"),
        home.join(".asdf/shims"),
        home.join(".asdf/bin"),
        home.join(".local/share/pnpm"),
        home.join(".bun/bin"),
        home.join(".npm-global/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ];

    #[cfg(windows)]
    let fallbacks: Vec<PathBuf> = {
        let mut list = vec![
            home.join(".local\\bin"),
            home.join(".bun\\bin"),
            PathBuf::from(r"C:\Program Files\GitHub CLI"),
            PathBuf::from(r"C:\Program Files\Git\cmd"),
        ];
        if let Some(appdata) = env::var_os("APPDATA") {
            list.push(PathBuf::from(&appdata).join("npm"));
        }
        if let Some(local_appdata) = env::var_os("LOCALAPPDATA") {
            let la = PathBuf::from(&local_appdata);
            list.push(la.join("Programs").join("Git").join("cmd"));
            list.push(la.join("Microsoft").join("WinGet").join("Links"));
        }
        list
    };

    for fb in fallbacks {
        let s = fb.to_string_lossy().into_owned();
        if !s.is_empty() && !entries.iter().any(|e| e == &s) {
            entries.push(s);
        }
    }

    let mut sep_buf = [0u8; 4];
    let sep_str = sep.encode_utf8(&mut sep_buf);
    entries.join(sep_str)
}

pub fn command_exists(bin: &str) -> bool {
    let path_var = build_command_path();
    let sep = path_separator();
    for dir in path_var.split(sep) {
        if dir.is_empty() {
            continue;
        }
        let dir_path = PathBuf::from(dir);
        let candidate = dir_path.join(bin);
        if candidate.is_file() {
            return true;
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                if dir_path.join(format!("{bin}.{ext}")).is_file() {
                    return true;
                }
            }
        }
    }
    false
}

pub fn run_command(
    program: &str,
    args: &[&str],
    stdin_input: Option<&str>,
    extra_env: &[(&str, &str)],
    timeout: Duration,
) -> Result<CommandResult, String> {
    run_command_streaming_inner(program, args, stdin_input, extra_env, timeout, None, false, |_| {})
}

pub fn run_command_streaming<F>(
    program: &str,
    args: &[&str],
    stdin_input: Option<&str>,
    extra_env: &[(&str, &str)],
    timeout: Duration,
    on_stdout_line: F,
) -> Result<CommandResult, String>
where
    F: FnMut(&str),
{
    run_command_streaming_inner(
        program,
        args,
        stdin_input,
        extra_env,
        timeout,
        None,
        false,
        on_stdout_line,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_command_streaming_cancellable<F>(
    program: &str,
    args: &[&str],
    stdin_input: Option<&str>,
    extra_env: &[(&str, &str)],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    stream_stderr: bool,
    on_line: F,
) -> Result<CommandResult, String>
where
    F: FnMut(&str),
{
    run_command_streaming_inner(
        program,
        args,
        stdin_input,
        extra_env,
        timeout,
        cancel,
        stream_stderr,
        on_line,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_command_streaming_inner<F>(
    program: &str,
    args: &[&str],
    stdin_input: Option<&str>,
    extra_env: &[(&str, &str)],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    stream_stderr: bool,
    mut on_line: F,
) -> Result<CommandResult, String>
where
    F: FnMut(&str),
{
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env("PATH", build_command_path())
        .stdin(if stdin_input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    for &(k, v) in extra_env {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("Failed to spawn `{program}`: {err}"))?;

    if let Some(input) = stdin_input
        && let Some(mut stdin) = child.stdin.take()
    {
        let text = input.to_string();
        thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
            let _ = stdin.flush();
        });
    }

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("Failed to capture stdout from `{program}`"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| format!("Failed to capture stderr from `{program}`"))?;

    let (tx_out, rx_out) = mpsc::channel::<String>();
    let tx_err_stream = if stream_stderr {
        Some(tx_out.clone())
    } else {
        None
    };

    let out_handle = thread::spawn(move || read_lines_to_channel(stdout, Some(tx_out)));
    let err_handle = thread::spawn(move || read_lines_to_channel(stderr, tx_err_stream));

    let start = Instant::now();
    let exit_code = loop {
        while let Ok(chunk) = rx_out.try_recv() {
            on_line(&chunk);
        }

        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Command cancelled.".to_string());
        }

        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(-1),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "`{program}` timed out after {}s.",
                        timeout.as_secs()
                    ));
                }
                thread::sleep(Duration::from_millis(16));
            }
            Err(err) => return Err(format!("Failed waiting for `{program}`: {err}")),
        }
    };

    let stdout_str = out_handle.join().unwrap_or_default();
    let stderr_str = err_handle.join().unwrap_or_default();

    while let Ok(chunk) = rx_out.try_recv() {
        on_line(&chunk);
    }

    Ok(CommandResult {
        stdout: stdout_str,
        stderr: stderr_str,
        exit_code,
    })
}

fn read_lines_to_channel<R: Read>(reader: R, tx: Option<mpsc::Sender<String>>) -> String {
    let mut full = String::new();
    let mut buf = BufReader::new(reader);
    let mut line = String::new();
    loop {
        line.clear();
        match buf.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                full.push_str(&line);
                if let Some(sender) = &tx {
                    let _ = sender.send(line.clone());
                }
            }
            Err(_) => break,
        }
    }
    full
}

pub fn run_command_bytes(
    program: &str,
    args: &[&str],
    extra_env: &[(&str, &str)],
    timeout: Duration,
) -> Result<(Vec<u8>, String, i32), String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env("PATH", build_command_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    for &(k, v) in extra_env {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("Failed to spawn `{program}`: {err}"))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("Failed to capture stdout from `{program}`"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| format!("Failed to capture stderr from `{program}`"))?;

    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let mut reader = BufReader::new(stdout);
        let _ = reader.read_to_end(&mut buf);
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut full = String::new();
        let mut reader = BufReader::new(stderr);
        let _ = reader.read_to_string(&mut full);
        full
    });

    let start = Instant::now();
    let exit_code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(-1),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "`{program}` timed out after {}s.",
                        timeout.as_secs()
                    ));
                }
                thread::sleep(Duration::from_millis(16));
            }
            Err(err) => return Err(format!("Failed waiting for `{program}`: {err}")),
        }
    };

    let stdout_bytes = out_handle.join().unwrap_or_default();
    let stderr_str = err_handle.join().unwrap_or_default();
    Ok((stdout_bytes, stderr_str, exit_code))
}

pub fn open_external_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Empty URL".to_string());
    }
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err(format!("Unsupported URL scheme: `{trimmed}`"));
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(trimmed)
            .env("PATH", build_command_path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open URL `{trimmed}` with `open`: {e}"))
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", trimmed])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open URL `{trimmed}` with `cmd /C start`: {e}"))
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Command::new("xdg-open")
            .arg(trimmed)
            .env("PATH", build_command_path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open URL `{trimmed}` with `xdg-open`: {e}"))
    }
}

pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let candidates: &[(&str, &[&str])] = &[("clip", &[])];
    #[cfg(not(target_os = "windows"))]
    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
        ("pbcopy", &[]),
    ];

    for &(bin, args) in candidates {
        if !command_exists(bin) {
            continue;
        }
        if let Ok(res) = run_command(bin, args, Some(text), &[], Duration::from_secs(3))
            && res.is_success()
        {
            return Ok(());
        }
    }
    Err("No clipboard helper found.".to_string())
}
