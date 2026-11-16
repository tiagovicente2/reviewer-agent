use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{
    AppSettings, CacheStats, CodeAgent, ColorMode, CustomInstruction, GeneratedReview,
    GitHubPullRequestDetails, ReviewLanguage,
};
use crate::policy::{is_publishable_finding, sanitize_review_text};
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

pub fn data_dir() -> PathBuf {
    let primary = config_dir();
    for legacy in legacy_electron_data_dirs() {
        if legacy != primary && legacy.join("generated-reviews.json").is_file() {
            return legacy;
        }
    }
    primary
}

pub fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory `{}`: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, content)
        .map_err(|e| format!("Failed to write temp file `{}`: {e}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, path) {
        if cfg!(windows) && path.exists() {
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path).map_err(|e| {
                format!("Failed to rename temp file to `{}`: {e}", path.display())
            })?;
        } else {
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
    }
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
    }

    let payload = StoredSettings {
        color_mode: normalized.color_mode,
        code_agent: normalized.code_agent,
        model: &normalized.model,
        review_language: normalized.review_language,
        review_export_directory: &normalized.review_export_directory,
        onboarding_complete: normalized.onboarding_complete,
    };

    let json = serde_json::to_string_pretty(&payload)
        .map_err(|e| format!("Failed to serialize settings: {e}"))?;
    write_atomic(path, &format!("{json}\n"))?;
    Ok(normalized)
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
        let mut file = self.load();
        let key = details.pr_key();
        let mut stored_details = details.clone();
        if !stored_details.diff.is_empty() {
            let diff_key = stored_details.head_key();
            file.diffs.insert(
                diff_key,
                CachedDiffEntry {
                    repo: stored_details.repo.clone(),
                    pull_request_number: stored_details.pull_request_number,
                    head_sha: stored_details.head_sha.clone(),
                    diff: stored_details.diff.clone(),
                    updated_at: now_iso_timestamp(),
                },
            );
            stored_details.diff = String::new();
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
        self.save(file)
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

    pub fn load(&self) -> HashMap<String, StoredReviewRecord> {
        self.with_map(Clone::clone)
    }

    pub fn save(&self, mut map: HashMap<String, StoredReviewRecord>) -> Result<(), String> {
        prune_map_by_updated_at(&mut map, MAX_SAVED_REVIEWS, |e| &e.updated_at);
        let json = serde_json::to_string_pretty(&map)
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
        let mut map = self.load();
        let key = format!("{repo}#{pull_request_number}:{head_sha}");
        map.insert(
            key,
            StoredReviewRecord {
                repo: repo.to_string(),
                pull_request_number,
                head_sha: head_sha.to_string(),
                review: review.clone(),
                updated_at: now_iso_timestamp(),
            },
        );
        self.save(map)
    }

    pub fn clear(&self) -> Result<(), String> {
        self.save(HashMap::new())
    }

    pub fn count(&self) -> usize {
        self.with_map(|map| map.len())
    }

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
    CacheStats {
        pull_request_details: details,
        pull_request_diffs: diffs,
        generated_reviews: review_store.count(),
    }
}

pub fn clear_all_caches() -> Result<CacheStats, String> {
    let pr_cache = PullRequestCache::default();
    let review_store = ReviewStore::default();
    pr_cache.clear()?;
    review_store.clear()?;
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
    lines.push(sanitize_review_text(&finding.body));
    lines.push(String::new());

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
        };

        let file_name = get_review_export_file_name(&details);
        assert_eq!(file_name, "review-anomalyco-rune-pr-42-abcdef1.md");

        let md = format_review_for_export(&details, &review);
        assert!(md.contains("# AI Review — anomalyco/rune #42"));
        assert!(md.contains("### 1. [HIGH] Off-by-one line index"));
        assert!(md.contains("`src/diff.rs:18-20`"));
        assert!(md.contains("```suggestion\nlet line = idx + 1;\n```"));
    }
}
