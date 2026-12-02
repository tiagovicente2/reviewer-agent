use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{
    AppSettings, CacheStats, CodeAgent, ColorMode, CustomInstruction, DiscardedFinding,
    GeneratedReview, GitHubPullRequestDetails, ReviewLanguage,
};
use crate::policy::{is_publishable_finding, merge_discarded_findings, sanitize_review_text};
use crate::process::{home_dir, run_command};

const MAX_CACHED_DETAILS: usize = 300;
const MAX_CACHED_DIFFS: usize = 150;
const MAX_SAVED_REVIEWS: usize = 200;

const DEFAULT_INSTRUCTIONS_ID: &str = "default-instructions";
const DEFAULT_INSTRUCTIONS_NAME: &str = "Default instructions";
const DEFAULT_REVIEWER_INSTRUCTIONS: &str = "# Reviewer Instructions\n\nAdd your custom instructions here to guide the AI reviewer.\n\nExamples:\n- Focus on security and error handling.\n- Keep suggestions concise and actionable.\n- Highlight missing tests when behavior changes.\n";

pub fn now_iso_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_unix_seconds_iso(secs)
}

pub fn format_unix_seconds_iso(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    // Howard Hinnant civil_from_days algorithm
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

pub fn config_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME") {
        let p = PathBuf::from(xdg);
        if !p.as_os_str().is_empty() {
            return p.join("reviewer-agent");
        }
    }
    home_dir().join(".config").join("reviewer-agent")
}

pub fn cache_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_CACHE_HOME") {
        let p = PathBuf::from(xdg);
        if !p.as_os_str().is_empty() {
            return p.join("reviewer-agent");
        }
    }
    home_dir().join(".cache").join("reviewer-agent")
}

pub fn legacy_electron_data_dirs() -> Vec<PathBuf> {
    let home = home_dir();
    let mut dirs = Vec::new();
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME") {
        let p = PathBuf::from(xdg);
        if !p.as_os_str().is_empty() {
            dirs.push(p.join("Reviewer Agent"));
            dirs.push(p.join("reviewer-agent"));
        }
    }
    if let Some(xdg_data) = env::var_os("XDG_DATA_HOME") {
        let p = PathBuf::from(xdg_data);
        if !p.as_os_str().is_empty() {
            dirs.push(p.join("reviewer-agent"));
        }
    }
    if let Some(appdata) = env::var_os("APPDATA") {
        let p = PathBuf::from(appdata);
        if !p.as_os_str().is_empty() {
            dirs.push(p.join("Reviewer Agent"));
            dirs.push(p.join("reviewer-agent"));
        }
    }
    dirs.push(home.join(".config").join("Reviewer Agent"));
    dirs.push(home.join(".config").join("reviewer-agent"));
    dirs.push(home.join(".local").join("share").join("reviewer-agent"));
    dirs.push(
        home.join("Library")
            .join("Application Support")
            .join("Reviewer Agent"),
    );
    dirs.push(
        home.join("Library")
            .join("Application Support")
            .join("reviewer-agent"),
    );
    dirs
}

#[derive(Clone, PartialEq, Eq)]
struct DataDirCacheKey {
    xdg_config: Option<OsString>,
    xdg_data: Option<OsString>,
    home: Option<OsString>,
}

static DATA_DIR_CACHE: OnceLock<Mutex<Option<(DataDirCacheKey, PathBuf)>>> = OnceLock::new();
static ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn data_dir() -> PathBuf {
    let key = DataDirCacheKey {
        xdg_config: env::var_os("XDG_CONFIG_HOME"),
        xdg_data: env::var_os("XDG_DATA_HOME"),
        home: env::var_os("HOME"),
    };
    let cache = DATA_DIR_CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_key, cached_dir)) = guard.as_ref()
            && *cached_key == key
        {
            return cached_dir.clone();
        }
    }

    let primary = config_dir();
    let mut resolved = primary.clone();
    for legacy in legacy_electron_data_dirs() {
        if legacy != primary && legacy.join("generated-reviews.json").is_file() {
            resolved = legacy;
            break;
        }
    }

    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((key, resolved.clone()));
    resolved
}

pub fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    write_atomic_with_mode(path, content, false)
}

/// Like [`write_atomic`] but restricts the file to the owner (`0o600` on Unix)
/// before it becomes visible, for files holding secrets such as session tokens.
pub fn write_atomic_private(path: &Path, content: &str) -> Result<(), String> {
    write_atomic_with_mode(path, content, true)
}

fn write_temp_file(tmp: &Path, content: &str, private: bool) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut file = opts.open(tmp)?;
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(content.as_bytes())?;
    file.flush()
}

fn write_atomic_with_mode(path: &Path, content: &str, private: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory `{}`: {e}", parent.display()))?;
    }
    let seq = ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data");
    let tmp = path.with_file_name(format!(".{base_name}.{pid}.{seq}.tmp"));
    write_temp_file(&tmp, content, private).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed to write temp file `{}`: {e}", tmp.display())
    })?;
    if let Err(err) = fs::rename(&tmp, path) {
        if cfg!(windows) && path.exists() {
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path).map_err(|e| {
                let _ = fs::remove_file(&tmp);
                format!("Failed to rename temp file to `{}`: {e}", path.display())
            })?;
        } else {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "Failed to rename temp file to `{}`: {err}",
                path.display()
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// App Settings
// ---------------------------------------------------------------------------

pub fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

pub fn load_app_settings() -> AppSettings {
    load_app_settings_from(&settings_path())
}

pub fn load_app_settings_from(path: &Path) -> AppSettings {
    let Ok(raw) = fs::read_to_string(path) else {
        return AppSettings::default();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return AppSettings::default();
    };

    let color_mode = match val.get("colorMode").and_then(|v| v.as_str()) {
        Some("light") => ColorMode::Light,
        Some("dark") => ColorMode::Dark,
        _ => ColorMode::System,
    };

    let code_agent = val
        .get("codeAgent")
        .and_then(|v| v.as_str())
        .and_then(CodeAgent::from_id)
        .unwrap_or(CodeAgent::Pi);

    let model = val
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let review_language = val
        .get("reviewLanguage")
        .and_then(|v| v.as_str())
        .and_then(ReviewLanguage::from_code)
        .unwrap_or(ReviewLanguage::En);

    let review_export_directory = val
        .get("reviewExportDirectory")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let onboarding_complete = val
        .get("onboardingComplete")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let enable_local_codebase = val
        .get("enableLocalCodebase")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let auto_clone_repos = val
        .get("autoCloneRepos")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let raw_roots: Vec<String> = val
        .get("localRepoRoots")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let local_repo_roots = normalize_repo_roots(&raw_roots);

    let remote_enabled = val
        .get("remoteEnabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let remote_server_url = normalize_remote_server_url(
        val.get("remoteServerUrl").and_then(|v| v.as_str()),
    );
    let remote_session_token = normalize_optional_text(
        val.get("remoteSessionToken").and_then(|v| v.as_str()),
    );
    let remote_github_login = normalize_optional_text(
        val.get("remoteGithubLogin").and_then(|v| v.as_str()),
    );

    let custom_instructions = get_reviewer_instructions_for_dir(
        path.parent().unwrap_or_else(|| Path::new(".")),
    );

    AppSettings {
        color_mode,
        code_agent,
        model,
        review_language,
        review_export_directory,
        custom_instructions,
        onboarding_complete,
        enable_local_codebase,
        auto_clone_repos,
        local_repo_roots,
        remote_enabled,
        remote_server_url,
        remote_session_token,
        remote_github_login,
    }
}

fn normalize_optional_text(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Trims whitespace and trailing slashes so `https://host/` and `https://host`
/// persist identically. Full scheme validation lives in `remote::normalize_base_url`.
pub fn normalize_remote_server_url(raw: Option<&str>) -> Option<String> {
    raw.map(|s| s.trim().trim_end_matches('/').trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn normalize_repo_roots(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub fn save_app_settings(settings: &AppSettings) -> Result<AppSettings, String> {
    save_app_settings_to(&settings_path(), settings)
}

pub fn save_app_settings_to(path: &Path, settings: &AppSettings) -> Result<AppSettings, String> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let instructions = save_reviewer_instructions_in_dir(dir, &settings.custom_instructions)?;

    let normalized = AppSettings {
        color_mode: settings.color_mode,
        code_agent: settings.code_agent,
        model: settings
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        review_language: settings.review_language,
        review_export_directory: settings
            .review_export_directory
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        custom_instructions: instructions,
        onboarding_complete: settings.onboarding_complete,
        enable_local_codebase: settings.enable_local_codebase,
        auto_clone_repos: settings.auto_clone_repos,
        local_repo_roots: normalize_repo_roots(&settings.local_repo_roots),
        remote_enabled: settings.remote_enabled,
        remote_server_url: normalize_remote_server_url(settings.remote_server_url.as_deref()),
        remote_session_token: normalize_optional_text(settings.remote_session_token.as_deref()),
        remote_github_login: normalize_optional_text(settings.remote_github_login.as_deref()),
    };

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct StoredSettings<'a> {
        color_mode: ColorMode,
        code_agent: CodeAgent,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: &'a Option<String>,
        review_language: ReviewLanguage,
        #[serde(skip_serializing_if = "Option::is_none")]
        review_export_directory: &'a Option<String>,
        onboarding_complete: bool,
        enable_local_codebase: bool,
        auto_clone_repos: bool,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        local_repo_roots: &'a Vec<String>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        remote_enabled: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        remote_server_url: &'a Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        remote_session_token: &'a Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        remote_github_login: &'a Option<String>,
    }

    let payload = StoredSettings {
        color_mode: normalized.color_mode,
        code_agent: normalized.code_agent,
        model: &normalized.model,
        review_language: normalized.review_language,
        review_export_directory: &normalized.review_export_directory,
        onboarding_complete: normalized.onboarding_complete,
        enable_local_codebase: normalized.enable_local_codebase,
        auto_clone_repos: normalized.auto_clone_repos,
        local_repo_roots: &normalized.local_repo_roots,
        remote_enabled: normalized.remote_enabled,
        remote_server_url: &normalized.remote_server_url,
        remote_session_token: &normalized.remote_session_token,
        remote_github_login: &normalized.remote_github_login,
    };

    let json = serde_json::to_string_pretty(&payload)
        .map_err(|e| format!("Failed to serialize settings: {e}"))?;
    // settings.json may hold the remote session token: keep it owner-only.
    write_atomic_private(path, &format!("{json}\n"))?;
    Ok(normalized)
}

// ---------------------------------------------------------------------------
// Panel Layout Persistence
// ---------------------------------------------------------------------------

pub const SIDEBAR_DEFAULT_WIDTH: f32 = 240.0;
pub const SIDEBAR_MIN_WIDTH: f32 = 190.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 480.0;
pub const INSPECTOR_DEFAULT_WIDTH: f32 = 250.0;
pub const INSPECTOR_MIN_WIDTH: f32 = 200.0;
pub const INSPECTOR_MAX_WIDTH: f32 = 520.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelLayoutState {
    pub sidebar_width: u32,
    pub sidebar_open: bool,
    pub inspector_width: u32,
    pub inspector_open: bool,
}

impl Default for PanelLayoutState {
    fn default() -> Self {
        Self {
            sidebar_width: SIDEBAR_DEFAULT_WIDTH as u32,
            sidebar_open: true,
            inspector_width: INSPECTOR_DEFAULT_WIDTH as u32,
            inspector_open: true,
        }
    }
}

pub fn normalize_panel_layout(layout: PanelLayoutState) -> PanelLayoutState {
    PanelLayoutState {
        sidebar_width: layout
            .sidebar_width
            .clamp(SIDEBAR_MIN_WIDTH as u32, SIDEBAR_MAX_WIDTH as u32),
        sidebar_open: layout.sidebar_open,
        inspector_width: layout
            .inspector_width
            .clamp(INSPECTOR_MIN_WIDTH as u32, INSPECTOR_MAX_WIDTH as u32),
        inspector_open: layout.inspector_open,
    }
}

pub fn layout_path() -> PathBuf {
    config_dir().join("layout.json")
}

pub fn load_panel_layout() -> PanelLayoutState {
    load_panel_layout_from(&layout_path())
}

pub fn load_panel_layout_from(path: &Path) -> PanelLayoutState {
    let Ok(raw) = fs::read_to_string(path) else {
        return PanelLayoutState::default();
    };
    let Ok(parsed) = serde_json::from_str::<PanelLayoutState>(&raw) else {
        return PanelLayoutState::default();
    };
    normalize_panel_layout(parsed)
}

pub fn save_panel_layout_to(path: &Path, layout: &PanelLayoutState) -> Result<(), String> {
    let normalized = normalize_panel_layout(*layout);
    let json = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("Failed to serialize panel layout: {e}"))?;
    write_atomic(path, &format!("{json}\n"))
}

// ---------------------------------------------------------------------------
// Reviewer Instructions
// ---------------------------------------------------------------------------

pub fn get_reviewer_instructions() -> Vec<CustomInstruction> {
    get_reviewer_instructions_for_dir(&config_dir())
}

pub fn get_reviewer_instructions_for_dir(dir: &Path) -> Vec<CustomInstruction> {
    let json_path = dir.join("reviewer-instructions.json");
    if let Ok(raw) = fs::read_to_string(&json_path)
        && let Ok(parsed) = serde_json::from_str::<Vec<CustomInstruction>>(&raw)
    {
        let cleaned = normalize_instructions(&parsed);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }

    let legacy_md = dir.join("reviewer-instructions.md");
    let initial = if let Ok(md) = fs::read_to_string(&legacy_md) {
        vec![CustomInstruction {
            id: DEFAULT_INSTRUCTIONS_ID.to_string(),
            name: DEFAULT_INSTRUCTIONS_NAME.to_string(),
            content: md,
        }]
    } else {
        vec![CustomInstruction {
            id: DEFAULT_INSTRUCTIONS_ID.to_string(),
            name: DEFAULT_INSTRUCTIONS_NAME.to_string(),
            content: DEFAULT_REVIEWER_INSTRUCTIONS.to_string(),
        }]
    };

    let _ = save_reviewer_instructions_in_dir(dir, &initial);
    initial
}

pub fn save_reviewer_instructions_in_dir(
    dir: &Path,
    instructions: &[CustomInstruction],
) -> Result<Vec<CustomInstruction>, String> {
    let cleaned = normalize_instructions(instructions);
    let json_path = dir.join("reviewer-instructions.json");
    let json = serde_json::to_string_pretty(&cleaned)
        .map_err(|e| format!("Failed to serialize reviewer instructions: {e}"))?;
    write_atomic(&json_path, &format!("{json}\n"))?;
    Ok(cleaned)
}

fn normalize_instructions(items: &[CustomInstruction]) -> Vec<CustomInstruction> {
    items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let id = if item.id.trim().is_empty() {
                format!("instruction-{}", idx + 1)
            } else {
                item.id.trim().to_string()
            };
            let name = if item.name.trim().is_empty() {
                format!("Instruction {}", idx + 1)
            } else {
                item.name.trim().to_string()
            };
            CustomInstruction {
                id,
                name,
                content: item.content.clone(),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Pull Request Cache
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedDetailsEntry {
    pub repo: String,
    pub pull_request_number: u64,
    pub details: GitHubPullRequestDetails,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedDiffEntry {
    pub repo: String,
    pub pull_request_number: u64,
    pub head_sha: String,
    pub diff: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestCacheFile {
    #[serde(default)]
    pub details: HashMap<String, CachedDetailsEntry>,
    #[serde(default)]
    pub diffs: HashMap<String, CachedDiffEntry>,
}

pub struct PullRequestCache {
    path: PathBuf,
}

impl Default for PullRequestCache {
    fn default() -> Self {
        Self::new(data_dir().join("pull-request-cache.json"))
    }
}

static PR_CACHE_MEM: OnceLock<Mutex<HashMap<PathBuf, PullRequestCacheFile>>> = OnceLock::new();
static REVIEW_STORE_MEM: OnceLock<Mutex<HashMap<PathBuf, HashMap<String, StoredReviewRecord>>>> =
    OnceLock::new();
static LEGACY_SQLITE_MIGRATED: OnceLock<()> = OnceLock::new();

fn pr_cache_mem() -> &'static Mutex<HashMap<PathBuf, PullRequestCacheFile>> {
    PR_CACHE_MEM.get_or_init(|| Mutex::new(HashMap::new()))
}

fn review_store_mem() -> &'static Mutex<HashMap<PathBuf, HashMap<String, StoredReviewRecord>>> {
    REVIEW_STORE_MEM.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Default)]
struct PersistQueueState {
    pr_paths: HashSet<PathBuf>,
    review_paths: HashSet<PathBuf>,
    settings_jobs: Vec<(PathBuf, AppSettings)>,
    layout_jobs: Vec<(PathBuf, PanelLayoutState)>,
}

static PERSIST_QUEUE: OnceLock<(Mutex<PersistQueueState>, Condvar)> = OnceLock::new();
static PERSIST_WORKER: OnceLock<()> = OnceLock::new();

fn persist_queue() -> &'static (Mutex<PersistQueueState>, Condvar) {
    PERSIST_QUEUE.get_or_init(|| (Mutex::new(PersistQueueState::default()), Condvar::new()))
}

fn ensure_persist_worker() {
    PERSIST_WORKER.get_or_init(|| {
        let _ = thread::Builder::new()
            .name("reviewer-persist".to_string())
            .spawn(|| {
                let (lock, cvar) = persist_queue();
                loop {
                    let (pr_paths, review_paths, settings_jobs, layout_jobs) = {
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while guard.pr_paths.is_empty()
                            && guard.review_paths.is_empty()
                            && guard.settings_jobs.is_empty()
                            && guard.layout_jobs.is_empty()
                        {
                            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        // Coalesce burst mutations briefly before serializing
                        let (mut g, _) = cvar
                            .wait_timeout(guard, Duration::from_millis(15))
                            .unwrap_or_else(|e| e.into_inner());
                        let prs: Vec<PathBuf> = g.pr_paths.drain().collect();
                        let revs: Vec<PathBuf> = g.review_paths.drain().collect();
                        let sets = std::mem::take(&mut g.settings_jobs);
                        let layouts = std::mem::take(&mut g.layout_jobs);
                        (prs, revs, sets, layouts)
                    };

                    for path in pr_paths {
                        let snapshot = {
                            let guard = pr_cache_mem().lock().unwrap_or_else(|e| e.into_inner());
                            guard.get(&path).cloned()
                        };
                        if let Some(file) = snapshot
                            && let Ok(json) = serde_json::to_string(&file)
                        {
                            let _ = write_atomic(&path, &format!("{json}\n"));
                        }
                    }

                    for path in review_paths {
                        let snapshot = {
                            let guard =
                                review_store_mem().lock().unwrap_or_else(|e| e.into_inner());
                            guard.get(&path).cloned()
                        };
                        if let Some(map) = snapshot
                            && let Ok(json) = serde_json::to_string(&map)
                        {
                            let _ = write_atomic(&path, &format!("{json}\n"));
                        }
                    }

                    // Only persist the latest settings per path
                    let mut latest_settings: HashMap<PathBuf, AppSettings> = HashMap::new();
                    for (path, settings) in settings_jobs {
                        latest_settings.insert(path, settings);
                    }
                    for (path, settings) in latest_settings {
                        let _ = save_app_settings_to(&path, &settings);
                    }

                    // Only persist the latest panel layout per path
                    let mut latest_layouts: HashMap<PathBuf, PanelLayoutState> = HashMap::new();
                    for (path, layout) in layout_jobs {
                        latest_layouts.insert(path, layout);
                    }
                    for (path, layout) in latest_layouts {
                        let _ = save_panel_layout_to(&path, &layout);
                    }
                }
            });
    });
}

fn schedule_pr_cache_flush(path: PathBuf) {
    ensure_persist_worker();
    let (lock, cvar) = persist_queue();
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    guard.pr_paths.insert(path);
    cvar.notify_all();
}

fn schedule_review_store_flush(path: PathBuf) {
    ensure_persist_worker();
    let (lock, cvar) = persist_queue();
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    guard.review_paths.insert(path);
    cvar.notify_all();
}

pub fn save_app_settings_async(settings: AppSettings) {
    ensure_persist_worker();
    let path = settings_path();
    let (lock, cvar) = persist_queue();
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    guard.settings_jobs.push((path, settings));
    cvar.notify_all();
}

pub fn save_panel_layout_async(layout: PanelLayoutState) {
    ensure_persist_worker();
    let path = layout_path();
    let (lock, cvar) = persist_queue();
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    guard.layout_jobs.push((path, layout));
    cvar.notify_all();
}

pub fn is_corrupted_protocol_review(review: &GeneratedReview) -> bool {
    if !review.findings.is_empty() {
        return false;
    }
    let s = review.summary.trim_start();
    s.starts_with("{\"type\":\"session\"")
        || s.starts_with("{\"type\":\"agent_start\"")
        || s.starts_with("{\"type\":\"turn_start\"")
        || s.starts_with("{\"type\":\"step_start\"")
        || s.starts_with("{\"type\":\"thread.started\"")
        || s.contains("\"errorMessage\"")
}

fn load_pr_cache_from_disk(path: &Path) -> PullRequestCacheFile {
    let Ok(raw) = fs::read_to_string(path) else {
        return PullRequestCacheFile::default();
    };
    if let Ok(parsed) = serde_json::from_str::<PullRequestCacheFile>(&raw) {
        return parsed;
    }
    // Tolerant per-entry fallback so one malformed entry never invalidates the cache.
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(&raw) else {
        return PullRequestCacheFile::default();
    };
    let mut out = PullRequestCacheFile::default();
    if let Some(Value::Object(details_map)) = root.get("details") {
        for (k, v) in details_map {
            if let Ok(entry) = serde_json::from_value::<CachedDetailsEntry>(v.clone()) {
                out.details.insert(k.clone(), entry);
            }
        }
    }
    if let Some(Value::Object(diffs_map)) = root.get("diffs") {
        for (k, v) in diffs_map {
            if let Ok(entry) = serde_json::from_value::<CachedDiffEntry>(v.clone()) {
                out.diffs.insert(k.clone(), entry);
            }
        }
    }
    out
}

impl PullRequestCache {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn with_cache<R>(&self, f: impl FnOnce(&PullRequestCacheFile) -> R) -> R {
        let mut guard = pr_cache_mem().lock().unwrap_or_else(|e| e.into_inner());
        let file = guard
            .entry(self.path.clone())
            .or_insert_with(|| load_pr_cache_from_disk(&self.path));
        f(file)
    }

    fn with_cache_mut<R>(&self, f: impl FnOnce(&mut PullRequestCacheFile) -> R) -> R {
        let mut guard = pr_cache_mem().lock().unwrap_or_else(|e| e.into_inner());
        let file = guard
            .entry(self.path.clone())
            .or_insert_with(|| load_pr_cache_from_disk(&self.path));
        f(file)
    }

    pub fn load(&self) -> PullRequestCacheFile {
        self.with_cache(Clone::clone)
    }

    pub fn save(&self, mut file: PullRequestCacheFile) -> Result<(), String> {
        prune_map_by_updated_at(&mut file.details, MAX_CACHED_DETAILS, |e| &e.updated_at);
        prune_map_by_updated_at(&mut file.diffs, MAX_CACHED_DIFFS, |e| &e.updated_at);
        let json = serde_json::to_string(&file)
            .map_err(|e| format!("Failed to serialize PR cache: {e}"))?;
        {
            let mut guard = pr_cache_mem().lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(self.path.clone(), file);
        }
        write_atomic(&self.path, &format!("{json}\n"))
    }

    pub fn get_fresh_details_if_cached(
        &self,
        repo: &str,
        pull_request_number: u64,
        min_updated_at: Option<&str>,
    ) -> Option<GitHubPullRequestDetails> {
        self.with_cache(|file| {
            let exact_key = format!("{repo}#{pull_request_number}");
            let entry = file.details.get(&exact_key).or_else(|| {
                file.details
                    .values()
                    .filter(|e| e.repo == repo && e.pull_request_number == pull_request_number)
                    .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
            })?;

            if let Some(min_ts) = min_updated_at
                && !min_ts.is_empty()
                && entry.updated_at.as_str() < min_ts
            {
                return None;
            }

            let mut details = entry.details.clone();
            if details.diff.is_empty() && !details.head_sha.is_empty() {
                let sha_key = format!("{repo}#{pull_request_number}:{}", details.head_sha);
                let v2_key = format!("{sha_key}:diff-v2");
                if let Some(d) = file.diffs.get(&sha_key).or_else(|| file.diffs.get(&v2_key)) {
                    details.diff = d.diff.clone();
                }
            }
            Some(details)
        })
    }

    pub fn get_details(&self, repo: &str, pull_request_number: u64) -> Option<GitHubPullRequestDetails> {
        self.get_fresh_details_if_cached(repo, pull_request_number, None)
    }

    pub fn save_details(&self, details: &GitHubPullRequestDetails) -> Result<(), String> {
        let key = details.pr_key();
        let mut stored_details = details.clone();
        let diff_entry = if !stored_details.diff.is_empty() {
            let diff_key = stored_details.head_key();
            let diff_str = std::mem::take(&mut stored_details.diff);
            Some((
                diff_key,
                CachedDiffEntry {
                    repo: stored_details.repo.clone(),
                    pull_request_number: stored_details.pull_request_number,
                    head_sha: stored_details.head_sha.clone(),
                    diff: diff_str,
                    updated_at: now_iso_timestamp(),
                },
            ))
        } else {
            None
        };

        self.with_cache_mut(|file| {
            if let Some((diff_key, entry)) = diff_entry {
                file.diffs.insert(diff_key, entry);
                prune_map_by_updated_at(&mut file.diffs, MAX_CACHED_DIFFS, |e| &e.updated_at);
            }
            file.details.insert(
                key,
                CachedDetailsEntry {
                    repo: stored_details.repo.clone(),
                    pull_request_number: stored_details.pull_request_number,
                    details: stored_details,
                    updated_at: now_iso_timestamp(),
                },
            );
            prune_map_by_updated_at(&mut file.details, MAX_CACHED_DETAILS, |e| &e.updated_at);
        });
        schedule_pr_cache_flush(self.path.clone());
        Ok(())
    }

    pub fn get_diff(&self, repo: &str, pull_request_number: u64, head_sha: &str) -> Option<String> {
        self.with_cache(|file| {
            let sha_key = format!("{repo}#{pull_request_number}:{head_sha}");
            let v2_key = format!("{sha_key}:diff-v2");
            file.diffs
                .get(&sha_key)
                .or_else(|| file.diffs.get(&v2_key))
                .map(|e| e.diff.clone())
        })
    }

    pub fn save_diff(
        &self,
        repo: &str,
        pull_request_number: u64,
        head_sha: &str,
        diff: &str,
    ) -> Result<(), String> {
        let mut file = self.load();
        let key = format!("{repo}#{pull_request_number}:{head_sha}");
        file.diffs.insert(
            key,
            CachedDiffEntry {
                repo: repo.to_string(),
                pull_request_number,
                head_sha: head_sha.to_string(),
                diff: diff.to_string(),
                updated_at: now_iso_timestamp(),
            },
        );
        self.save(file)
    }

    pub fn clear(&self) -> Result<(), String> {
        self.save(PullRequestCacheFile::default())
    }

    pub fn counts(&self) -> (usize, usize) {
        self.with_cache(|file| (file.details.len(), file.diffs.len()))
    }
}

// ---------------------------------------------------------------------------
// Generated Reviews Store
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredReviewRecord {
    pub repo: String,
    pub pull_request_number: u64,
    pub head_sha: String,
    pub review: GeneratedReview,
    pub updated_at: String,
}

pub struct ReviewStore {
    path: PathBuf,
}

impl Default for ReviewStore {
    fn default() -> Self {
        let store = Self::new(data_dir().join("generated-reviews.json"));
        LEGACY_SQLITE_MIGRATED.get_or_init(|| {
            store.migrate_legacy_sqlite_if_needed();
        });
        store
    }
}

impl ReviewStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn with_map<R>(&self, f: impl FnOnce(&HashMap<String, StoredReviewRecord>) -> R) -> R {
        let mut guard = review_store_mem().lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.entry(self.path.clone()).or_insert_with(|| {
            let Ok(raw) = fs::read_to_string(&self.path) else {
                return HashMap::new();
            };
            serde_json::from_str::<HashMap<String, StoredReviewRecord>>(&raw).unwrap_or_default()
        });
        f(map)
    }

    fn with_map_mut<R>(&self, f: impl FnOnce(&mut HashMap<String, StoredReviewRecord>) -> R) -> R {
        let mut guard = review_store_mem().lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.entry(self.path.clone()).or_insert_with(|| {
            let Ok(raw) = fs::read_to_string(&self.path) else {
                return HashMap::new();
            };
            serde_json::from_str::<HashMap<String, StoredReviewRecord>>(&raw).unwrap_or_default()
        });
        f(map)
    }

    pub fn load(&self) -> HashMap<String, StoredReviewRecord> {
        self.with_map(Clone::clone)
    }

    pub fn save(&self, mut map: HashMap<String, StoredReviewRecord>) -> Result<(), String> {
        prune_map_by_updated_at(&mut map, MAX_SAVED_REVIEWS, |e| &e.updated_at);
        let json = serde_json::to_string(&map)
            .map_err(|e| format!("Failed to serialize reviews store: {e}"))?;
        {
            let mut guard = review_store_mem().lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(self.path.clone(), map);
        }
        write_atomic(&self.path, &format!("{json}\n"))
    }

    pub fn get_saved_review(
        &self,
        repo: &str,
        pull_request_number: u64,
        head_sha: &str,
    ) -> Option<GeneratedReview> {
        let key = format!("{repo}#{pull_request_number}:{head_sha}");
        self.with_map(|map| {
            map.get(&key)
                .filter(|r| !is_corrupted_protocol_review(&r.review))
                .map(|r| r.review.clone())
        })
    }

    pub fn get_latest_review_for_pr(
        &self,
        repo: &str,
        pull_request_number: u64,
    ) -> Option<GeneratedReview> {
        let prefix = format!("{repo}#{pull_request_number}:");
        self.with_map(|map| {
            map.iter()
                .filter(|(k, r)| k.starts_with(&prefix) && !is_corrupted_protocol_review(&r.review))
                .max_by(|a, b| a.1.updated_at.cmp(&b.1.updated_at))
                .map(|(_, v)| v.review.clone())
        })
    }

    pub fn save_generated_review(
        &self,
        repo: &str,
        pull_request_number: u64,
        head_sha: &str,
        review: &GeneratedReview,
    ) -> Result<(), String> {
        if is_corrupted_protocol_review(review) {
            return Ok(());
        }
        let key = format!("{repo}#{pull_request_number}:{head_sha}");
        let record = StoredReviewRecord {
            repo: repo.to_string(),
            pull_request_number,
            head_sha: head_sha.to_string(),
            review: review.clone(),
            updated_at: now_iso_timestamp(),
        };
        self.with_map_mut(|map| {
            map.insert(key, record);
            prune_map_by_updated_at(map, MAX_SAVED_REVIEWS, |e| &e.updated_at);
        });
        schedule_review_store_flush(self.path.clone());
        Ok(())
    }

    pub fn clear(&self) -> Result<(), String> {
        self.save(HashMap::new())
    }

    pub fn count(&self) -> usize {
        self.with_map(|map| map.len())
    }
}

const MAX_DISCARDED_PRS: usize = 200;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredDiscardedRecord {
    pub items: Vec<DiscardedFinding>,
    pub updated_at: String,
}

static DISCARDED_STORE_MEM: OnceLock<Mutex<HashMap<PathBuf, HashMap<String, StoredDiscardedRecord>>>> =
    OnceLock::new();

fn discarded_store_mem() -> &'static Mutex<HashMap<PathBuf, HashMap<String, StoredDiscardedRecord>>> {
    DISCARDED_STORE_MEM.get_or_init(|| Mutex::new(HashMap::new()))
}

pub struct DiscardedFindingsStore {
    path: PathBuf,
}

impl Default for DiscardedFindingsStore {
    fn default() -> Self {
        Self::new(config_dir().join("discarded-findings.json"))
    }
}

impl DiscardedFindingsStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn pr_key(repo: &str, number: u64) -> String {
        format!("{}#{}", repo.trim().to_ascii_lowercase(), number)
    }

    fn with_map<R>(&self, f: impl FnOnce(&HashMap<String, StoredDiscardedRecord>) -> R) -> R {
        let mut guard = discarded_store_mem()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let map = guard.entry(self.path.clone()).or_insert_with(|| {
            let Ok(raw) = fs::read_to_string(&self.path) else {
                return HashMap::new();
            };
            serde_json::from_str::<HashMap<String, StoredDiscardedRecord>>(&raw).unwrap_or_default()
        });
        f(map)
    }

    fn mutate_and_save(
        &self,
        f: impl FnOnce(&mut HashMap<String, StoredDiscardedRecord>),
    ) -> Result<(), String> {
        let snapshot = {
            let mut guard = discarded_store_mem()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let map = guard.entry(self.path.clone()).or_insert_with(|| {
                let Ok(raw) = fs::read_to_string(&self.path) else {
                    return HashMap::new();
                };
                serde_json::from_str::<HashMap<String, StoredDiscardedRecord>>(&raw)
                    .unwrap_or_default()
            });
            f(map);
            prune_map_by_updated_at(map, MAX_DISCARDED_PRS, |e| &e.updated_at);
            map.clone()
        };
        let json = serde_json::to_string(&snapshot)
            .map_err(|e| format!("Failed to serialize discarded findings store: {e}"))?;
        write_atomic(&self.path, &format!("{json}\n"))
    }

    pub fn get_for_pr(&self, repo: &str, number: u64) -> Vec<DiscardedFinding> {
        let key = Self::pr_key(repo, number);
        self.with_map(|map| map.get(&key).map(|r| r.items.clone()).unwrap_or_default())
    }

    pub fn add_for_pr(
        &self,
        repo: &str,
        number: u64,
        item: DiscardedFinding,
    ) -> Result<(), String> {
        self.merge_for_pr(repo, number, vec![item])
    }

    pub fn merge_for_pr(
        &self,
        repo: &str,
        number: u64,
        items: Vec<DiscardedFinding>,
    ) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        let key = Self::pr_key(repo, number);
        self.mutate_and_save(|map| {
            let rec = map.entry(key).or_default();
            merge_discarded_findings(&mut rec.items, items);
            rec.updated_at = now_iso_timestamp();
        })
    }
}

impl ReviewStore {

    fn migrate_legacy_sqlite_if_needed(&self) {
        if self.path.is_file() {
            return;
        }
        let mut candidates = Vec::new();
        if let Some(parent) = self.path.parent() {
            candidates.push(parent.join("review-agent.sqlite"));
            candidates.push(parent.join("reviews.sqlite"));
        }
        for dir in legacy_electron_data_dirs() {
            candidates.push(dir.join("review-agent.sqlite"));
            candidates.push(dir.join("reviews.sqlite"));
        }

        let Some(sqlite_path) = candidates.into_iter().find(|p| p.is_file()) else {
            return;
        };
        let sqlite_str = sqlite_path.to_string_lossy();
        let queries = [
            "SELECT repo, pr_number, head_sha, review_json, updated_at FROM generated_reviews ORDER BY updated_at DESC LIMIT 200;",
            "SELECT repo, pull_request_number AS pr_number, head_sha, review_json, updated_at FROM generated_reviews ORDER BY updated_at DESC LIMIT 200;",
        ];

        let mut stdout = String::new();
        for query in queries {
            if let Ok(res) = run_command(
                "sqlite3",
                &["-json", &sqlite_str, query],
                None,
                &[],
                Duration::from_secs(5),
            ) && res.is_success()
                && !res.stdout.trim().is_empty()
            {
                stdout = res.stdout;
                break;
            }
        }
        if stdout.trim().is_empty() {
            return;
        }

        #[derive(Deserialize)]
        struct SqliteRow {
            repo: String,
            #[serde(alias = "pull_request_number")]
            pr_number: u64,
            head_sha: String,
            review_json: String,
            updated_at: String,
        }

        let Ok(rows) = serde_json::from_str::<Vec<SqliteRow>>(&stdout) else {
            return;
        };
        let mut map = HashMap::new();
        for row in rows {
            if let Ok(review) = serde_json::from_str::<GeneratedReview>(&row.review_json) {
                let key = format!("{}#{}:{}", row.repo, row.pr_number, row.head_sha);
                map.insert(
                    key,
                    StoredReviewRecord {
                        repo: row.repo,
                        pull_request_number: row.pr_number,
                        head_sha: row.head_sha,
                        review,
                        updated_at: row.updated_at,
                    },
                );
            }
        }
        if !map.is_empty() {
            let _ = self.save(map);
        }
    }
}

pub fn load_cache_stats() -> CacheStats {
    let pr_cache = PullRequestCache::default();
    let review_store = ReviewStore::default();
    let (details, diffs) = pr_cache.counts();
    let (cached_repos, cached_worktrees) = crate::repo::repo_cache_counts();
    CacheStats {
        pull_request_details: details,
        pull_request_diffs: diffs,
        generated_reviews: review_store.count(),
        cached_repos,
        cached_worktrees,
    }
}

pub fn clear_all_caches() -> Result<CacheStats, String> {
    let pr_cache = PullRequestCache::default();
    let review_store = ReviewStore::default();
    pr_cache.clear()?;
    review_store.clear()?;
    crate::repo::clear_repo_caches()?;
    Ok(CacheStats::default())
}

fn prune_map_by_updated_at<V, F>(map: &mut HashMap<String, V>, max_entries: usize, get_ts: F)
where
    F: Fn(&V) -> &str,
{
    if map.len() <= max_entries {
        return;
    }
    let mut keys_with_ts: Vec<(String, String)> = map
        .iter()
        .map(|(k, v)| (k.clone(), get_ts(v).to_string()))
        .collect();
    // Sort newest first
    keys_with_ts.sort_by(|a, b| b.1.cmp(&a.1));
    for (key, _) in keys_with_ts.into_iter().skip(max_entries) {
        map.remove(&key);
    }
}

// ---------------------------------------------------------------------------
// Markdown Export
// ---------------------------------------------------------------------------

pub fn get_review_export_file_name(details: &GitHubPullRequestDetails) -> String {
    let safe_repo: String = details
        .repo
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let short_sha = if details.head_sha.is_empty() {
        "head"
    } else {
        details.short_head_sha()
    };
    format!(
        "review-{safe_repo}-pr-{}-{short_sha}.md",
        details.pull_request_number
    )
}

pub fn format_review_for_export(
    details: &GitHubPullRequestDetails,
    review: &GeneratedReview,
) -> String {
    let summary = sanitize_review_text(&review.summary);
    let summary_text = if summary.is_empty() {
        "No summary provided.".to_string()
    } else {
        summary
    };

    let publishable: Vec<_> = review
        .findings
        .iter()
        .filter(|f| is_publishable_finding(f))
        .collect();
    let additional: Vec<_> = review
        .findings
        .iter()
        .filter(|f| !is_publishable_finding(f))
        .collect();

    let mut lines = vec![
        format!("# AI Review — {} #{}", details.repo, details.pull_request_number),
        String::new(),
        format!("- **Title:** {}", details.title),
        format!("- **URL:** {}", details.url),
        format!("- **Head SHA:** `{}`", details.head_sha),
        format!("- **Model:** {}", review.model_label),
        format!("- **Generated At:** {}", review.generated_at),
        format!(
            "- **Verdict Recommendation:** `{}`",
            review.verdict_recommendation.as_str()
        ),
        format!("- **Overall Severity:** `{}`", review.severity.as_str()),
        String::new(),
        "## Summary".to_string(),
        String::new(),
        summary_text,
        String::new(),
        format!("## Publishable Findings ({})", publishable.len()),
        String::new(),
    ];

    if publishable.is_empty() {
        lines.push("No high-confidence line-specific findings.".to_string());
        lines.push(String::new());
    } else {
        for (i, finding) in publishable.iter().enumerate() {
            append_exported_finding(&mut lines, i + 1, finding);
        }
    }

    if !additional.is_empty() {
        lines.push(format!("## Additional Notes ({})", additional.len()));
        lines.push(String::new());
        for (i, finding) in additional.iter().enumerate() {
            append_exported_finding(&mut lines, i + 1, finding);
        }
    }

    lines.join("\n").trim_end().to_string() + "\n"
}

fn append_exported_finding(
    lines: &mut Vec<String>,
    index: usize,
    finding: &crate::model::ReviewFinding,
) {
    lines.push(format!(
        "### {index}. [{}] {}",
        finding.severity.label(),
        finding.title
    ));
    lines.push(String::new());
    lines.push(format!("- **Location:** `{}`", finding.location_label()));
    lines.push(format!(
        "- **Confidence:** {}%",
        (finding.confidence.clamp(0.0, 1.0) * 100.0).round() as u32
    ));
    if finding.is_published() {
        if let Some(url) = finding
            .publication
            .as_ref()
            .and_then(|p| p.comment_url.as_deref())
        {
            lines.push(format!("- **Status:** Published ({url})"));
        } else {
            lines.push("- **Status:** Published".to_string());
        }
    }
    lines.push(String::new());
    let body_clean = sanitize_review_text(&finding.body);
    lines.push(body_clean.clone());
    lines.push(String::new());

    let comment_clean = sanitize_review_text(finding.comment_body());
    if !comment_clean.is_empty() && comment_clean != body_clean {
        lines.push("**GitHub comment:**".to_string());
        lines.push(String::new());
        lines.push(comment_clean);
        lines.push(String::new());
    }

    if let Some(fix) = finding
        .fix_suggestion
        .as_deref()
        .map(sanitize_review_text)
        .filter(|s| !s.is_empty())
    {
        lines.push("**Suggested fix:**".to_string());
        lines.push(String::new());
        lines.push("```suggestion".to_string());
        lines.push(fix);
        lines.push("```".to_string());
        lines.push(String::new());
    }
}

pub fn export_review_to_file(
    details: &GitHubPullRequestDetails,
    review: &GeneratedReview,
    export_dir: Option<&str>,
) -> Result<PathBuf, String> {
    let dir = export_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let downloads = home_dir().join("Downloads");
            if downloads.is_dir() {
                downloads
            } else {
                home_dir()
            }
        });

    let file_name = get_review_export_file_name(details);
    let full_path = dir.join(file_name);
    let markdown = format_review_for_export(details, review);
    write_atomic(&full_path, &markdown)?;
    Ok(full_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ReviewFinding, ReviewSeverity, VerdictRecommendation};

    #[test]
    fn formats_iso_timestamps() {
        assert_eq!(format_unix_seconds_iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            format_unix_seconds_iso(1_700_000_000),
            "2023-11-14T22:13:20Z"
        );
    }

    #[test]
    fn exports_markdown_review_cleanly() {
        let details = GitHubPullRequestDetails {
            repo: "anomalyco/rune".into(),
            pull_request_number: 42,
            title: "Add split diff view".into(),
            author: "octocat".into(),
            url: "https://github.com/anomalyco/rune/pull/42".into(),
            head_sha: "abcdef1234567890".into(),
            ..Default::default()
        };
        let review = GeneratedReview {
            summary: "Solid implementation with one edge case.".into(),
            publishable_body: "Solid implementation.".into(),
            verdict_recommendation: VerdictRecommendation::RequestChanges,
            severity: ReviewSeverity::High,
            findings: vec![ReviewFinding {
                id: "f1".into(),
                severity: ReviewSeverity::High,
                title: "Off-by-one line index".into(),
                file_path: "src/diff.rs".into(),
                line_start: Some(18),
                line_end: Some(20),
                code_snippet: None,
                body: "Line numbers are 1-based.".into(),
                suggested_comment_body: None,
                fix_suggestion: Some("let line = idx + 1;".into()),
                confidence: 0.92,
                publication: None,
            }],
            inline_comments: vec![],
            raw_output: String::new(),
            model_label: "claude (sonnet)".into(),
            generated_at: "2026-03-01T12:00:00Z".into(),
            reviewed_head_sha: "abcdef1234567890".into(),
            diff_was_truncated: false,
            context_mode: None,
            source: None,
        };

        let file_name = get_review_export_file_name(&details);
        assert_eq!(file_name, "review-anomalyco-rune-pr-42-abcdef1.md");

        let md = format_review_for_export(&details, &review);
        assert!(md.contains("# AI Review — anomalyco/rune #42"));
        assert!(md.contains("### 1. [HIGH] Off-by-one line index"));
        assert!(md.contains("`src/diff.rs:18-20`"));
        assert!(md.contains("```suggestion\nlet line = idx + 1;\n```"));
    }

    #[test]
    fn app_settings_round_trips_local_codebase_and_preserves_legacy_defaults() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "reviewer-agent-settings-test-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        // Legacy settings JSON without new keys keeps opt-in defaults
        fs::write(&path, r#"{"colorMode":"dark","codeAgent":"claude"}"#).unwrap();
        let legacy = load_app_settings_from(&path);
        assert!(legacy.enable_local_codebase);
        assert!(legacy.auto_clone_repos);
        assert!(legacy.local_repo_roots.is_empty());

        // Round-trip modified values with deduplication and trimming
        let updated = AppSettings {
            enable_local_codebase: false,
            auto_clone_repos: false,
            local_repo_roots: vec![
                " ~/Projects ".into(),
                "".into(),
                "~/Projects".into(),
                "/work/repos".into(),
            ],
            ..legacy
        };
        let saved = save_app_settings_to(&path, &updated).unwrap();
        assert!(!saved.enable_local_codebase);
        assert!(!saved.auto_clone_repos);
        assert_eq!(saved.local_repo_roots, vec!["~/Projects", "/work/repos"]);

        let reloaded = load_app_settings_from(&path);
        assert!(!reloaded.enable_local_codebase);
        assert!(!reloaded.auto_clone_repos);
        assert_eq!(reloaded.local_repo_roots, vec!["~/Projects", "/work/repos"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_settings_round_trips_remote_fields_with_private_permissions() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "reviewer-agent-remote-settings-test-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        // Legacy settings without remote keys default to local-only mode.
        fs::write(&path, r#"{"colorMode":"dark"}"#).unwrap();
        let legacy = load_app_settings_from(&path);
        assert!(!legacy.remote_enabled);
        assert_eq!(legacy.remote_server_url, None);
        assert_eq!(legacy.remote_session_token, None);
        assert_eq!(legacy.remote_github_login, None);
        assert!(legacy.enable_local_codebase);

        let updated = AppSettings {
            remote_enabled: true,
            remote_server_url: Some("  https://reviewer.example.com/// ".into()),
            remote_session_token: Some(" sess-123 ".into()),
            remote_github_login: Some("octocat".into()),
            ..legacy
        };
        let saved = save_app_settings_to(&path, &updated).unwrap();
        assert!(saved.remote_enabled);
        assert_eq!(saved.remote_server_url.as_deref(), Some("https://reviewer.example.com"));
        assert_eq!(saved.remote_session_token.as_deref(), Some("sess-123"));

        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"remoteServerUrl\": \"https://reviewer.example.com\""));
        assert!(raw.contains("\"remoteEnabled\": true"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let reloaded = load_app_settings_from(&path);
        assert!(reloaded.remote_enabled);
        assert_eq!(reloaded.remote_server_url.as_deref(), Some("https://reviewer.example.com"));
        assert_eq!(reloaded.remote_session_token.as_deref(), Some("sess-123"));
        assert_eq!(reloaded.remote_github_login.as_deref(), Some("octocat"));
        assert!(!format!("{reloaded:?}").contains("sess-123"));

        // Clearing the token and disabling remote drops the keys entirely.
        let cleared = AppSettings {
            remote_enabled: false,
            remote_session_token: None,
            remote_github_login: Some("   ".into()),
            ..reloaded
        };
        let saved = save_app_settings_to(&path, &cleared).unwrap();
        assert_eq!(saved.remote_github_login, None);
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("remoteSessionToken"));
        assert!(!raw.contains("remoteEnabled"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn panel_layout_round_trips_and_clamps_bounds() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "reviewer-agent-panel-layout-test-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layout.json");

        assert_eq!(load_panel_layout_from(&path), PanelLayoutState::default());

        let saved = PanelLayoutState {
            sidebar_width: 340,
            sidebar_open: true,
            inspector_width: 410,
            inspector_open: false,
        };
        save_panel_layout_to(&path, &saved).unwrap();
        assert_eq!(load_panel_layout_from(&path), saved);

        let extreme = PanelLayoutState {
            sidebar_width: 999,
            sidebar_open: false,
            inspector_width: 10,
            inspector_open: true,
        };
        save_panel_layout_to(&path, &extreme).unwrap();
        assert_eq!(
            load_panel_layout_from(&path),
            PanelLayoutState {
                sidebar_width: SIDEBAR_MAX_WIDTH as u32,
                sidebar_open: false,
                inspector_width: INSPECTOR_MIN_WIDTH as u32,
                inspector_open: true,
            }
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discarded_findings_store_round_trips_and_deduplicates() {
        let dir = std::env::temp_dir().join(format!(
            "reviewer-agent-discarded-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let path = dir.join("discarded-findings.json");
        let store = DiscardedFindingsStore::new(path);
        let item = DiscardedFinding {
            file_path: "src/app.rs".into(),
            line_start: Some(12),
            line_end: Some(14),
            title: "Avoid extra clone".into(),
            body: "Can borrow instead of cloning.".into(),
            discarded_at: "2026-12-01T16:00:00Z".into(),
        };
        store.add_for_pr("Org/Repo", 42, item.clone()).unwrap();
        // Duplicate with different case/prefix should not create a second entry.
        let dup = DiscardedFinding {
            file_path: "./src/app.rs".into(),
            ..item.clone()
        };
        store.add_for_pr("org/repo", 42, dup).unwrap();

        let loaded = store.get_for_pr("org/repo", 42);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].title, "Avoid extra clone");

        let _ = fs::remove_dir_all(&dir);
    }
}
