use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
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
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn build_command_path() -> String {
    let home = home_dir();
    let current = env::var("PATH").unwrap_or_default();
    let mut entries = Vec::new();
    for entry in current.split(':') {
        let trimmed = entry.trim();
        if !trimmed.is_empty() && !entries.iter().any(|e: &String| e == trimmed) {
            entries.push(trimmed.to_string());
        }
    }

    let fallbacks = [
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

    for fb in fallbacks {
        let s = fb.to_string_lossy().into_owned();
        if !s.is_empty() && !entries.iter().any(|e| e == &s) {
            entries.push(s);
        }
    }

    entries.join(":")
}

pub fn command_exists(bin: &str) -> bool {
    let path_var = build_command_path();
    for dir in path_var.split(':') {
        if dir.is_empty() {
            continue;
        }
        let candidate = PathBuf::from(dir).join(bin);
        if candidate.is_file() {
            return true;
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
    run_command_streaming(program, args, stdin_input, extra_env, timeout, |_| {})
}

pub fn run_command_streaming<F>(
    program: &str,
    args: &[&str],
    stdin_input: Option<&str>,
    extra_env: &[(&str, &str)],
    timeout: Duration,
    mut on_stdout_line: F,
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

    if let Some(input) = stdin_input {
        if let Some(mut stdin) = child.stdin.take() {
            let text = input.to_string();
            thread::spawn(move || {
                let _ = stdin.write_all(text.as_bytes());
                let _ = stdin.flush();
            });
        }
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
    let out_handle = thread::spawn(move || {
        let mut full = String::new();
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    full.push_str(&line);
                    let _ = tx_out.send(line.clone());
                }
                Err(_) => break,
            }
        }
        full
    });

    let err_handle = thread::spawn(move || {
        let mut full = String::new();
        let mut reader = BufReader::new(stderr);
        let _ = reader.read_to_string(&mut full);
        full
    });

    let start = Instant::now();
    let exit_code = loop {
        while let Ok(chunk) = rx_out.try_recv() {
            on_stdout_line(&chunk);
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

    while let Ok(chunk) = rx_out.try_recv() {
        on_stdout_line(&chunk);
    }

    let stdout_str = out_handle.join().unwrap_or_default();
    let stderr_str = err_handle.join().unwrap_or_default();

    Ok(CommandResult {
        stdout: stdout_str,
        stderr: stderr_str,
        exit_code,
    })
}

pub fn open_external_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Empty URL".to_string());
    }
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(not(target_os = "macos"))]
    let opener = "xdg-open";

    Command::new(opener)
        .arg(trimmed)
        .env("PATH", build_command_path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open URL `{trimmed}` with `{opener}`: {e}"))
}

pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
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
        if let Ok(res) = run_command(bin, args, Some(text), &[], Duration::from_secs(3)) {
            if res.is_success() {
                return Ok(());
            }
        }
    }
    Err("No clipboard helper found (tried wl-copy, xclip, xsel, pbcopy).".to_string())
}
