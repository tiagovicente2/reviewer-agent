use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use crate::model::AppSettings;
use crate::process::{home_dir, run_command, run_command_in_dir};
use crate::storage::cache_dir;

const MAX_REPO_GUIDELINES_CHARS: usize = 12_000;
const STALE_WORKTREE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const SKIP_SCAN_DIRS: &[&str] = &["node_modules", "target", "vendor", "dist", "build"];

static WORKTREE_SEQ: AtomicU64 = AtomicU64::new(0);
static REPO_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorktreeSource {
    LocalClone,
    CachedBareClone,
}

/// Detached read-only git worktree checked out at the PR HEAD commit.
/// Automatically removes and prunes itself when dropped so user branches and
/// working trees remain untouched.
pub struct ReviewWorktree {
    pub path: PathBuf,
    pub git_source_dir: PathBuf,
    pub source: WorktreeSource,
    pub repo_context_instructions: Option<String>,
}

impl Drop for ReviewWorktree {
    fn drop(&mut self) {
        let src = self.git_source_dir.to_string_lossy().into_owned();
        let wt = self.path.to_string_lossy().into_owned();
        let _ = run_command(
            "git",
            &["-C", &src, "worktree", "remove", "--force", &wt],
            None,
            &[("GIT_TERMINAL_PROMPT", "0")],
            Duration::from_secs(15),
        );
        if self.path.exists() {
            let _ = fs::remove_dir_all(&self.path);
        }
        let _ = run_command(
            "git",
            &["-C", &src, "worktree", "prune"],
            None,
            &[("GIT_TERMINAL_PROMPT", "0")],
            Duration::from_secs(10),
        );
    }
}

fn repo_mutex(repo_key: &str) -> Arc<Mutex<()>> {
    let map = REPO_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(repo_key.to_ascii_lowercase())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return home_dir();
    }
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        return home_dir().join(rest);
    }
    PathBuf::from(trimmed)
}

pub fn default_repo_roots() -> Vec<PathBuf> {
    let home = home_dir();
    let candidates = [
        "Projects",
        "projects",
        "Code",
        "code",
        "dev",
        "src",
        "workspace",
        "repos",
    ];
    candidates
        .into_iter()
        .map(|name| home.join(name))
        .filter(|p| p.is_dir())
        .collect()
}

pub fn effective_repo_roots(configured: &[String]) -> Vec<PathBuf> {
    let custom: Vec<PathBuf> = configured
        .iter()
        .map(|s| expand_tilde(s))
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    if !custom.is_empty() {
        return custom;
    }
    default_repo_roots()
}

fn sanitize_slug(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = out.trim_start_matches('.');
    if trimmed.is_empty() || trimmed == ".." {
        "repo".to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_valid_repo_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && !seg.starts_with('-')
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn validate_repo_slug(repo: &str) -> Result<(&str, &str), String> {
    let trimmed = repo.trim();
    let mut parts = trimmed.split('/');
    let Some(owner) = parts.next() else {
        return Err(format!("Invalid repository slug `{repo}`."));
    };
    let Some(name) = parts.next() else {
        return Err(format!("Invalid repository slug `{repo}`."));
    };
    if parts.next().is_some() || !is_valid_repo_segment(owner) || !is_valid_repo_segment(name) {
        return Err(format!("Invalid repository slug `{repo}`."));
    }
    Ok((owner, name))
}

fn is_valid_commit_sha(sha: &str) -> bool {
    let len = sha.len();
    (4..=64).contains(&len) && sha.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn parse_github_repo_from_remote_url(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }

    let path_part = if let Some(idx) = trimmed.find("://") {
        let after_scheme = &trimmed[idx + 3..];
        let (_, path) = after_scheme.split_once('/')?;
        path
    } else if let Some((_, after_colon)) = trimmed.split_once(':') {
        after_colon.trim_start_matches('/')
    } else {
        return None;
    };

    let without_git = path_part.strip_suffix(".git").unwrap_or(path_part);
    let mut parts = without_git.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if parts.next().is_some() || !is_valid_repo_segment(owner) || !is_valid_repo_segment(name) {
        return None;
    }

    Some(format!(
        "{}/{}",
        owner.to_ascii_lowercase(),
        name.to_ascii_lowercase()
    ))
}

pub fn extract_remote_urls_from_git_config(content: &str) -> Vec<String> {
    let mut origin_urls = Vec::new();
    let mut other_urls = Vec::new();
    let mut current_remote: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            current_remote = line
                .strip_prefix("[remote \"")
                .and_then(|s| s.strip_suffix("\"]"))
                .map(str::to_string);
            continue;
        }
        if let Some(remote_name) = current_remote.as_deref()
            && let Some((key, val)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            let url = val.trim().to_string();
            if !url.is_empty() {
                if remote_name == "origin" {
                    origin_urls.push(url);
                } else {
                    other_urls.push(url);
                }
            }
        }
    }

    origin_urls.extend(other_urls);
    origin_urls
}

fn dir_matches_repo(candidate: &Path, target_slug_lower: &str) -> bool {
    // Only inspect primary clones whose `.git` is a directory (skip nested worktrees).
    let git_dir = candidate.join(".git");
    if !git_dir.is_dir() {
        return false;
    }
    let Ok(cfg) = fs::read_to_string(git_dir.join("config")) else {
        return false;
    };
    extract_remote_urls_from_git_config(&cfg)
        .into_iter()
        .filter_map(|u| parse_github_repo_from_remote_url(&u))
        .any(|slug| slug == target_slug_lower)
}

fn should_skip_scan_dir(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    name.starts_with('.') || SKIP_SCAN_DIRS.contains(&name)
}

pub fn find_local_clone(repo_slug: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let (owner, name) = validate_repo_slug(repo_slug).ok()?;
    let target = format!("{owner}/{name}").to_ascii_lowercase();
    let mut visited = HashSet::new();

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        // Depth 0: root itself might be the clone.
        if visited.insert(root.clone()) && dir_matches_repo(root, &target) {
            return Some(root.clone());
        }

        let Ok(entries_d1) = fs::read_dir(root) else {
            continue;
        };
        let mut subdirs_d1 = Vec::new();
        for entry in entries_d1.flatten() {
            let path = entry.path();
            if !path.is_dir() || should_skip_scan_dir(&path) || !visited.insert(path.clone()) {
                continue;
            }
            if dir_matches_repo(&path, &target) {
                return Some(path);
            }
            subdirs_d1.push(path);
        }

        // Depth 2: e.g. ~/Projects/org/repo
        for d1 in subdirs_d1 {
            let Ok(entries_d2) = fs::read_dir(&d1) else {
                continue;
            };
            for entry in entries_d2.flatten() {
                let path = entry.path();
                if !path.is_dir() || should_skip_scan_dir(&path) || !visited.insert(path.clone()) {
                    continue;
                }
                if dir_matches_repo(&path, &target) {
                    return Some(path);
                }
            }
        }
    }

    None
}

fn ensure_bare_cache_clone(
    repo: &str,
    cache_base: &Path,
    cancel: Option<&AtomicBool>,
    on_status: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let (owner, name) = validate_repo_slug(repo)?;
    let repos_dir = cache_base.join("repos");
    fs::create_dir_all(&repos_dir)
        .map_err(|e| format!("Failed to create repo cache dir: {e}"))?;

    let bare_dir = repos_dir.join(format!("{}__{}.git", sanitize_slug(owner), sanitize_slug(name)));
    if bare_dir.join("HEAD").is_file() {
        return Ok(bare_dir);
    }
    if bare_dir.exists() {
        let _ = fs::remove_dir_all(&bare_dir);
    }

    on_status(&format!("Cloning blobless cache for `{repo}`..."));
    let bare_str = bare_dir.to_string_lossy().into_owned();
    let res = run_command_in_dir(
        "gh",
        &[
            "repo",
            "clone",
            repo,
            &bare_str,
            "--",
            "--bare",
            "--filter=blob:none",
            "--no-tags",
        ],
        None,
        None,
        &[("GIT_TERMINAL_PROMPT", "0")],
        Duration::from_secs(180),
        cancel,
    );

    match res {
        Ok(out) if out.is_success() && bare_dir.join("HEAD").is_file() => Ok(bare_dir),
        Ok(out) => {
            let _ = fs::remove_dir_all(&bare_dir);
            let msg = out.stderr.trim();
            Err(if msg.is_empty() {
                format!("`gh repo clone {repo}` exited with code {}.", out.exit_code)
            } else {
                msg.to_string()
            })
        }
        Err(err) => {
            let _ = fs::remove_dir_all(&bare_dir);
            Err(err)
        }
    }
}

fn commit_exists_in_repo(git_dir_str: &str, sha: &str) -> bool {
    if !is_valid_commit_sha(sha) {
        return false;
    }
    let spec = format!("{sha}^{{commit}}");
    run_command(
        "git",
        &["-C", git_dir_str, "cat-file", "-e", &spec],
        None,
        &[("GIT_TERMINAL_PROMPT", "0")],
        Duration::from_secs(10),
    )
    .is_ok_and(|r| r.is_success())
}

fn fetch_pr_commit_into_object_cache(
    git_dir_str: &str,
    pr_number: u64,
    head_sha: &str,
    cancel: Option<&AtomicBool>,
) -> Result<String, String> {
    if commit_exists_in_repo(git_dir_str, head_sha) {
        return Ok(head_sha.to_string());
    }

    let pr_ref = format!("refs/pull/{pr_number}/head");
    let fetch_pr = run_command_in_dir(
        "git",
        &["-C", git_dir_str, "fetch", "--no-tags", "origin", &pr_ref],
        None,
        None,
        &[("GIT_TERMINAL_PROMPT", "0")],
        Duration::from_secs(120),
        cancel,
    )?;

    if commit_exists_in_repo(git_dir_str, head_sha) {
        return Ok(head_sha.to_string());
    }

    if is_valid_commit_sha(head_sha) {
        let fetch_sha = run_command_in_dir(
            "git",
            &["-C", git_dir_str, "fetch", "--no-tags", "origin", head_sha],
            None,
            None,
            &[("GIT_TERMINAL_PROMPT", "0")],
            Duration::from_secs(120),
            cancel,
        )?;
        if commit_exists_in_repo(git_dir_str, head_sha) {
            return Ok(head_sha.to_string());
        }
        if fetch_pr.is_success() {
            return Ok("FETCH_HEAD".to_string());
        }
        let msg = fetch_sha.stderr.trim();
        return Err(if msg.is_empty() {
            format!("Failed to fetch PR commit `{head_sha}` from origin.")
        } else {
            msg.to_string()
        });
    }

    if fetch_pr.is_success() {
        return Ok("FETCH_HEAD".to_string());
    }

    let msg = fetch_pr.stderr.trim();
    Err(if msg.is_empty() {
        format!("Failed to fetch `{pr_ref}` from origin.")
    } else {
        msg.to_string()
    })
}

fn prune_stale_worktrees_dir(worktrees_root: &Path) {
    let Ok(entries) = fs::read_dir(worktrees_root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified = meta.modified().unwrap_or(now);
        if now.duration_since(modified).unwrap_or(Duration::ZERO) > STALE_WORKTREE_MAX_AGE {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    &s[..idx]
}

fn read_repo_guidelines(worktree_path: &Path) -> Option<String> {
    let canon_wt = fs::canonicalize(worktree_path).ok()?;
    let mut parts = Vec::new();
    let mut total = 0usize;

    for name in ["AGENTS.md", "CLAUDE.md"] {
        let candidate = worktree_path.join(name);
        let Ok(meta) = fs::symlink_metadata(&candidate) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let Ok(canon) = fs::canonicalize(&candidate) else {
            continue;
        };
        if !canon.starts_with(&canon_wt) {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&canon) else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let remaining = MAX_REPO_GUIDELINES_CHARS.saturating_sub(total);
        if remaining == 0 {
            break;
        }
        let snippet = truncate_utf8(trimmed, remaining);
        total += snippet.len();
        if snippet.len() < trimmed.len() {
            parts.push(format!("### {name}\n{snippet}\n\n... [Truncated]"));
        } else {
            parts.push(format!("### {name}\n{snippet}"));
        }
    }

    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

pub fn prepare_review_worktree(
    repo: &str,
    pr_number: u64,
    head_sha: &str,
    settings: &AppSettings,
    cancel: Option<&AtomicBool>,
    mut on_status: impl FnMut(&str),
) -> Result<ReviewWorktree, String> {
    prepare_review_worktree_in(
        repo,
        pr_number,
        head_sha,
        settings,
        &cache_dir(),
        cancel,
        &mut on_status,
    )
}

pub fn prepare_review_worktree_in(
    repo: &str,
    pr_number: u64,
    head_sha: &str,
    settings: &AppSettings,
    cache_base: &Path,
    cancel: Option<&AtomicBool>,
    on_status: &mut dyn FnMut(&str),
) -> Result<ReviewWorktree, String> {
    let (owner, name) = validate_repo_slug(repo)?;
    let repo_key = format!("{owner}/{name}").to_ascii_lowercase();
    let repo_lock = repo_mutex(&repo_key);
    let _guard = repo_lock.lock().unwrap_or_else(|e| e.into_inner());

    let worktrees_root = cache_base.join("worktrees");
    fs::create_dir_all(&worktrees_root)
        .map_err(|e| format!("Failed to create worktree cache dir: {e}"))?;
    prune_stale_worktrees_dir(&worktrees_root);

    let roots = effective_repo_roots(&settings.local_repo_roots);
    let (git_source_dir, source) = if let Some(local) = find_local_clone(repo, &roots) {
        on_status(&format!("Found local clone at `{}`.", local.display()));
        (local, WorktreeSource::LocalClone)
    } else if settings.auto_clone_repos {
        let bare = ensure_bare_cache_clone(repo, cache_base, cancel, on_status)?;
        (bare, WorktreeSource::CachedBareClone)
    } else {
        return Err("No local clone found and auto-clone is disabled.".to_string());
    };

    let git_dir_str = git_source_dir.to_string_lossy().into_owned();
    let target_commit = if commit_exists_in_repo(&git_dir_str, head_sha) {
        head_sha.to_string()
    } else {
        on_status(&format!(
            "Fetching PR #{pr_number} commit into isolated git object cache..."
        ));
        fetch_pr_commit_into_object_cache(&git_dir_str, pr_number, head_sha, cancel)?
    };

    let short_sha = if is_valid_commit_sha(head_sha) {
        &head_sha[..head_sha.len().min(7)]
    } else {
        "head"
    };
    let seq = WORKTREE_SEQ.fetch_add(1, Ordering::Relaxed);
    let wt_name = format!(
        "{}-{}-pr{pr_number}-{short_sha}-{}-{seq}",
        sanitize_slug(owner),
        sanitize_slug(name),
        std::process::id(),
    );
    let wt_path = worktrees_root.join(wt_name);
    if wt_path.exists() {
        let _ = fs::remove_dir_all(&wt_path);
    }

    on_status(&format!(
        "Creating detached read-only worktree at `{short_sha}`..."
    ));
    let wt_str = wt_path.to_string_lossy().into_owned();
    let add_res = run_command_in_dir(
        "git",
        &[
            "-C",
            &git_dir_str,
            "worktree",
            "add",
            "--detach",
            "--force",
            &wt_str,
            &target_commit,
        ],
        None,
        None,
        &[("GIT_TERMINAL_PROMPT", "0")],
        Duration::from_secs(120),
        cancel,
    )?;

    if !add_res.is_success() || !wt_path.is_dir() {
        let _ = fs::remove_dir_all(&wt_path);
        let msg = add_res.stderr.trim();
        return Err(if msg.is_empty() {
            format!("`git worktree add` failed with code {}.", add_res.exit_code)
        } else {
            msg.to_string()
        });
    }

    let repo_context_instructions = read_repo_guidelines(&wt_path);

    Ok(ReviewWorktree {
        path: wt_path,
        git_source_dir,
        source,
        repo_context_instructions,
    })
}

fn count_subdirs(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .count()
}

pub fn repo_cache_counts() -> (usize, usize) {
    let base = cache_dir();
    (
        count_subdirs(&base.join("repos")),
        count_subdirs(&base.join("worktrees")),
    )
}

pub fn clear_repo_caches() -> Result<(), String> {
    let base = cache_dir();
    for sub in ["worktrees", "repos"] {
        let dir = base.join(sub);
        if dir.exists() {
            fs::remove_dir_all(&dir)
                .map_err(|e| format!("Failed to remove `{}`: {e}", dir.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "reviewer-agent-repo-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let res = run_command(
            "git",
            args,
            None,
            &[("GIT_TERMINAL_PROMPT", "0")],
            Duration::from_secs(15),
        )
        .unwrap();
        assert!(
            res.is_success(),
            "git {args:?} in {} failed: {}",
            dir.display(),
            res.stderr
        );
        res.stdout.trim().to_string()
    }

    #[test]
    fn parses_github_remote_urls() {
        assert_eq!(
            parse_github_repo_from_remote_url("git@github.com:Px-Center/px-torre-core.git"),
            Some("px-center/px-torre-core".into())
        );
        assert_eq!(
            parse_github_repo_from_remote_url("git@github-work:anomalyco/rune.git"),
            Some("anomalyco/rune".into())
        );
        assert_eq!(
            parse_github_repo_from_remote_url("ssh://git@github.com/anomalyco/opencode.git"),
            Some("anomalyco/opencode".into())
        );
        assert_eq!(
            parse_github_repo_from_remote_url("https://github.com/anomalyco/rune/"),
            Some("anomalyco/rune".into())
        );
        assert_eq!(
            parse_github_repo_from_remote_url("https://x-access-token@github.com/org/repo.git"),
            Some("org/repo".into())
        );
        assert_eq!(parse_github_repo_from_remote_url("not-a-url"), None);
    }

    #[test]
    fn extracts_origin_first_from_git_config() {
        let cfg = r#"
[core]
	repositoryformatversion = 0
[remote "upstream"]
	url = https://github.com/upstream/project.git
[remote "origin"]
	url = git@github.com:fork/project.git
	fetch = +refs/heads/*:refs/remotes/origin/*
"#;
        let urls = extract_remote_urls_from_git_config(cfg);
        assert_eq!(
            urls,
            vec![
                "git@github.com:fork/project.git",
                "https://github.com/upstream/project.git",
            ]
        );
    }

    #[test]
    fn prepares_detached_worktree_without_touching_user_branch_or_dirty_files() {
        let tmp = make_temp_dir("worktree");
        let roots_dir = tmp.join("projects");
        let cache_dir = tmp.join("cache");
        let repo_dir = roots_dir.join("demo-repo");
        fs::create_dir_all(&repo_dir).unwrap();

        let repo_str = repo_dir.to_string_lossy().into_owned();
        git(&repo_dir, &["-C", &repo_str, "init", "-b", "main"]);
        git(
            &repo_dir,
            &["-C", &repo_str, "config", "user.email", "test@example.com"],
        );
        git(
            &repo_dir,
            &["-C", &repo_str, "config", "user.name", "Test User"],
        );
        git(
            &repo_dir,
            &[
                "-C",
                &repo_str,
                "remote",
                "add",
                "origin",
                "git@github.com:acme/demo-repo.git",
            ],
        );

        fs::write(repo_dir.join("lib.rs"), "pub fn v() -> i32 { 1 }\n").unwrap();
        git(&repo_dir, &["-C", &repo_str, "add", "."]);
        git(&repo_dir, &["-C", &repo_str, "commit", "-m", "init"]);

        // Create a PR branch with new code + AGENTS.md, then return user to dirty main.
        git(&repo_dir, &["-C", &repo_str, "checkout", "-b", "feat/pr"]);
        fs::write(repo_dir.join("lib.rs"), "pub fn v() -> i32 { 2 }\n").unwrap();
        fs::write(repo_dir.join("AGENTS.md"), "Always check edge cases.\n").unwrap();
        git(&repo_dir, &["-C", &repo_str, "add", "."]);
        git(&repo_dir, &["-C", &repo_str, "commit", "-m", "pr commit"]);
        let pr_sha = git(&repo_dir, &["-C", &repo_str, "rev-parse", "HEAD"]);

        git(&repo_dir, &["-C", &repo_str, "checkout", "main"]);
        fs::write(repo_dir.join("lib.rs"), "pub fn dirty_user_edit() {}\n").unwrap();
        fs::write(repo_dir.join("untracked.txt"), "keep me\n").unwrap();

        let settings = AppSettings {
            enable_local_codebase: true,
            auto_clone_repos: false,
            local_repo_roots: vec![roots_dir.to_string_lossy().into_owned()],
            ..Default::default()
        };

        let mut statuses = Vec::new();
        let wt_path = {
            let wt = prepare_review_worktree_in(
                "acme/demo-repo",
                77,
                &pr_sha,
                &settings,
                &cache_dir,
                None,
                &mut |msg| statuses.push(msg.to_string()),
            )
            .unwrap();

            assert_eq!(wt.source, WorktreeSource::LocalClone);
            assert!(wt.path.is_dir());
            assert_eq!(
                fs::read_to_string(wt.path.join("lib.rs")).unwrap(),
                "pub fn v() -> i32 { 2 }\n"
            );
            assert!(!wt.path.join("untracked.txt").exists());
            assert!(
                wt.repo_context_instructions
                    .as_deref()
                    .unwrap_or("")
                    .contains("Always check edge cases.")
            );

            // Original user repo branch and dirty files stayed completely untouched.
            let branch = git(&repo_dir, &["-C", &repo_str, "branch", "--show-current"]);
            assert_eq!(branch, "main");
            assert_eq!(
                fs::read_to_string(repo_dir.join("lib.rs")).unwrap(),
                "pub fn dirty_user_edit() {}\n"
            );
            assert_eq!(
                fs::read_to_string(repo_dir.join("untracked.txt")).unwrap(),
                "keep me\n"
            );
            wt.path.clone()
        };

        // Drop removes the worktree directory and cleans up git metadata.
        assert!(!wt_path.exists());
        let list = git(&repo_dir, &["-C", &repo_str, "worktree", "list"]);
        assert!(!list.contains(&wt_path.to_string_lossy().to_string()));

        let _ = fs::remove_dir_all(&tmp);
    }
}
