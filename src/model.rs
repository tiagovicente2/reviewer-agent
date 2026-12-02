//! Domain models and shared schemas for Reviewer Agent.
//!
//! All persisted types use `#[serde(rename_all = "camelCase")]` to maintain 100%
//! backwards-compatibility with `~/.config/reviewer-agent/*.json` and the user data stores.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Info,
    Success,
    Warning,
    Error,
    Danger,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    Dark,
    Light,
    #[default]
    System,
}

pub type ColorModePreference = ColorMode;

impl ColorMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Dark, Self::Light];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::System => 0,
            Self::Dark => 1,
            Self::Light => 2,
        }
    }

    pub fn from_index(i: usize) -> Self {
        match i {
            1 => Self::Dark,
            2 => Self::Light,
            _ => Self::System,
        }
    }

    pub fn resolve_dark(self, system_dark: bool) -> bool {
        match self {
            Self::Dark => true,
            Self::Light => false,
            Self::System => system_dark,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeAgent {
    #[default]
    Pi,
    Claude,
    Opencode,
    Codex,
}

impl CodeAgent {
    pub const ALL: [Self; 4] = [Self::Pi, Self::Claude, Self::Opencode, Self::Codex];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Claude => "claude",
            Self::Opencode => "opencode",
            Self::Codex => "codex",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pi" => Some(Self::Pi),
            "claude" => Some(Self::Claude),
            "opencode" => Some(Self::Opencode),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pi => "Pi",
            Self::Claude => "Claude Code",
            Self::Opencode => "OpenCode",
            Self::Codex => "Codex CLI",
        }
    }

    pub fn binary_name(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Claude => "claude",
            Self::Opencode => "opencode",
            Self::Codex => "codex",
        }
    }

    pub fn command(self) -> &'static str {
        self.binary_name()
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Pi => "Fast local coding agent with structured JSON streaming.",
            Self::Claude => "Anthropic Claude Code CLI with stream-json events.",
            Self::Opencode => "Anomaly OpenCode CLI in pure JSON mode.",
            Self::Codex => "OpenAI Codex CLI running in read-only sandbox.",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Pi => "pi-agent",
            Self::Claude => "sonnet",
            Self::Opencode => "opencode/default",
            Self::Codex => "gpt-5.3-codex",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Pi => 0,
            Self::Claude => 1,
            Self::Opencode => 2,
            Self::Codex => 3,
        }
    }

    pub fn from_index(i: usize) -> Self {
        match i {
            1 => Self::Claude,
            2 => Self::Opencode,
            3 => Self::Codex,
            _ => Self::Pi,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewLanguage {
    #[default]
    #[serde(rename = "en", alias = "english")]
    En,
    #[serde(rename = "pt-BR", alias = "portuguese", alias = "pt")]
    PtBr,
    #[serde(rename = "es", alias = "spanish")]
    Es,
    #[serde(rename = "fr", alias = "french")]
    Fr,
    #[serde(rename = "de", alias = "german")]
    De,
    #[serde(rename = "ja", alias = "japanese")]
    Ja,
    #[serde(rename = "zh-CN", alias = "chinese", alias = "zh")]
    ZhCn,
}

impl ReviewLanguage {
    pub const ALL: [Self; 7] = [
        Self::En,
        Self::PtBr,
        Self::Es,
        Self::Fr,
        Self::De,
        Self::Ja,
        Self::ZhCn,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::PtBr => "pt-BR",
            Self::Es => "es",
            Self::Fr => "fr",
            Self::De => "de",
            Self::Ja => "ja",
            Self::ZhCn => "zh-CN",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "en" | "english" | "en-us" => Some(Self::En),
            "pt-br" | "pt" | "portuguese" => Some(Self::PtBr),
            "es" | "spanish" => Some(Self::Es),
            "fr" | "french" => Some(Self::Fr),
            "de" | "german" => Some(Self::De),
            "ja" | "japanese" => Some(Self::Ja),
            "zh-cn" | "zh" | "chinese" => Some(Self::ZhCn),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::PtBr => "Portuguese (BR)",
            Self::Es => "Spanish",
            Self::Fr => "French",
            Self::De => "German",
            Self::Ja => "Japanese",
            Self::ZhCn => "Chinese (Simplified)",
        }
    }

    pub fn prompt_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::PtBr => "Brazilian Portuguese (pt-BR)",
            Self::Es => "Spanish",
            Self::Fr => "French",
            Self::De => "German",
            Self::Ja => "Japanese",
            Self::ZhCn => "Simplified Chinese (zh-CN)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomInstruction {
    pub id: String,
    pub name: String,
    pub content: String,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub color_mode: ColorMode,
    #[serde(default)]
    pub code_agent: CodeAgent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub review_language: ReviewLanguage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_export_directory: Option<String>,
    #[serde(default)]
    pub custom_instructions: Vec<CustomInstruction>,
    #[serde(default)]
    pub onboarding_complete: bool,
    #[serde(default = "default_true")]
    pub enable_local_codebase: bool,
    #[serde(default = "default_true")]
    pub auto_clone_repos: bool,
    #[serde(default)]
    pub local_repo_roots: Vec<String>,
    /// Remote reviewer server integration (opt-in; local-only when disabled).
    #[serde(default)]
    pub remote_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_server_url: Option<String>,
    /// Server-issued bearer token. Never log or display this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_session_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_github_login: Option<String>,
}

impl std::fmt::Debug for AppSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppSettings")
            .field("color_mode", &self.color_mode)
            .field("code_agent", &self.code_agent)
            .field("model", &self.model)
            .field("review_language", &self.review_language)
            .field("review_export_directory", &self.review_export_directory)
            .field("custom_instructions", &self.custom_instructions.len())
            .field("onboarding_complete", &self.onboarding_complete)
            .field("enable_local_codebase", &self.enable_local_codebase)
            .field("auto_clone_repos", &self.auto_clone_repos)
            .field("local_repo_roots", &self.local_repo_roots)
            .field("remote_enabled", &self.remote_enabled)
            .field("remote_server_url", &self.remote_server_url)
            .field(
                "remote_session_token",
                &self.remote_session_token.as_ref().map(|_| "<redacted>"),
            )
            .field("remote_github_login", &self.remote_github_login)
            .finish()
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            color_mode: ColorMode::System,
            code_agent: CodeAgent::Pi,
            model: None,
            review_language: ReviewLanguage::En,
            review_export_directory: None,
            custom_instructions: vec![CustomInstruction {
                id: "default-instructions".to_string(),
                name: "Default instructions".to_string(),
                content: "# Reviewer Instructions\n\nAdd your custom instructions here to guide the AI reviewer.\n\nExamples:\n- Focus on security and error handling.\n- Keep suggestions concise and actionable.\n- Highlight missing tests when behavior changes.\n".to_string(),
            }],
            onboarding_complete: false,
            enable_local_codebase: true,
            auto_clone_repos: true,
            local_repo_roots: Vec::new(),
            remote_enabled: false,
            remote_server_url: None,
            remote_session_token: None,
            remote_github_login: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAvailability {
    pub id: CodeAgent,
    pub installed: bool,
    pub ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelListResult {
    pub models: Vec<ModelOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubAuthState {
    pub cli_installed: bool,
    pub authenticated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewRequestType {
    #[default]
    Direct,
    Team,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InboxFilter {
    #[default]
    All,
    Direct,
    Team,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubPullRequestSummary {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub repo: String,
    pub author: String,
    pub url: String,
    pub updated_at: String,
    #[serde(default)]
    pub is_draft: bool,
    #[serde(default)]
    pub review_request_type: ReviewRequestType,
    #[serde(default)]
    pub requested_reviewers: Vec<String>,
}

impl GitHubPullRequestSummary {
    pub fn key(&self) -> String {
        format!("{}#{}", self.repo, self.number)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchMode {
    #[default]
    Smart,
    Repo,
    Author,
    Title,
    ReviewRequested,
}

impl SearchMode {
    pub const ALL: [Self; 5] = [
        Self::Smart,
        Self::Repo,
        Self::Author,
        Self::Title,
        Self::ReviewRequested,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Smart => "All",
            Self::Repo => "Repo",
            Self::Author => "Author",
            Self::Title => "Title",
            Self::ReviewRequested => "Reviewer",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Smart => "Filter inbox or search URL / repo#123",
            Self::Repo => "Filter or search repo (e.g. px-painel)",
            Self::Author => "Filter or search @author",
            Self::Title => "Filter or search PR title",
            Self::ReviewRequested => "Filter or search @reviewer",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubPullRequestReview {
    pub author: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submitted_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubPullRequestReviewRequest {
    pub login: String,
    #[serde(rename = "type")]
    pub kind: String, // "user" | "team"
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubThreadComment {
    pub author: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubPullRequestReviewThread {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default)]
    pub is_resolved: bool,
    #[serde(default)]
    pub is_outdated: bool,
    #[serde(default)]
    pub comments: Vec<GitHubThreadComment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubPullRequestDetails {
    pub repo: String,
    pub pull_request_number: u64,
    pub title: String,
    pub author: String,
    pub url: String,
    pub body: String,
    pub state: String,
    #[serde(default)]
    pub is_draft: bool,
    pub head_sha: String,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub changed_files_count: usize,
    pub additions: u32,
    pub deletions: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_decision: Option<String>,
    #[serde(default)]
    pub reviews: Vec<GitHubPullRequestReview>,
    #[serde(default)]
    pub review_requests: Vec<GitHubPullRequestReviewRequest>,
    #[serde(default)]
    pub review_threads: Vec<GitHubPullRequestReviewThread>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<GitHubThreadComment>,
    #[serde(default)]
    pub files: Vec<ChangedFile>,
    #[serde(default)]
    pub diff: String,
    #[serde(skip)]
    pub diff_error: Option<String>,
}

impl GitHubPullRequestDetails {
    pub fn pr_key(&self) -> String {
        format!("{}#{}", self.repo, self.pull_request_number)
    }

    pub fn head_key(&self) -> String {
        format!("{}#{}:{}", self.repo, self.pull_request_number, self.head_sha)
    }

    pub fn short_head_sha(&self) -> &str {
        let len = self.head_sha.len().min(7);
        &self.head_sha[..len]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewSeverity {
    Critical,
    High,
    Medium,
    Low,
    #[default]
    Info,
}

impl ReviewSeverity {
    pub const PRIORITY: [Self; 5] = [
        Self::Critical,
        Self::High,
        Self::Medium,
        Self::Low,
        Self::Info,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Info => "info",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "CRITICAL",
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
            Self::Info => "INFO",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "critical" => Some(Self::Critical),
            "high" => Some(Self::High),
            "medium" => Some(Self::Medium),
            "low" => Some(Self::Low),
            "info" => Some(Self::Info),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictRecommendation {
    #[default]
    Comment,
    Approve,
    RequestChanges,
}

impl VerdictRecommendation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Approve => "approve",
            Self::RequestChanges => "request_changes",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Comment => "Comment recommended",
            Self::Approve => "Approve recommended",
            Self::RequestChanges => "Changes requested",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "comment" => Some(Self::Comment),
            "approve" => Some(Self::Approve),
            "request_changes" => Some(Self::RequestChanges),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFindingPublication {
    pub state: String, // "published"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_url: Option<String>,
}

impl ReviewFindingPublication {
    pub fn is_published(&self) -> bool {
        self.state == "published"
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFinding {
    pub id: String,
    pub severity: ReviewSeverity,
    pub title: String,
    pub file_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_end: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_snippet: Option<String>,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_comment_body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix_suggestion: Option<String>,
    #[serde(default = "default_confidence")]
    pub confidence: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publication: Option<ReviewFindingPublication>,
}

fn default_confidence() -> f64 {
    0.5
}

impl ReviewFinding {
    pub fn is_published(&self) -> bool {
        self.publication
            .as_ref()
            .is_some_and(ReviewFindingPublication::is_published)
    }

    pub fn comment_body(&self) -> &str {
        self.suggested_comment_body
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.body)
    }

    pub fn location_label(&self) -> String {
        match (self.line_start, self.line_end) {
            (Some(s), Some(e)) if e > s => format!("{}:{s}-{e}", self.file_path),
            (Some(s), _) => format!("{}:{s}", self.file_path),
            (None, _) => self.file_path.clone(),
        }
    }

    pub fn target_line(&self) -> Option<u32> {
        match (self.line_start, self.line_end) {
            (Some(s), Some(e)) if e > s => Some(e),
            (Some(s), _) => Some(s),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewInlineComment {
    pub path: String,
    pub line: u32,
    pub side: String, // "RIGHT" | "LEFT"
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewContextMode {
    LocalWorktree,
    CachedCloneWorktree,
    DiffOnly,
}

impl ReviewContextMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::LocalWorktree => "Local worktree",
            Self::CachedCloneWorktree => "Cached worktree",
            Self::DiffOnly => "Diff only",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewSource {
    Local,
    Cloud,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedReview {
    pub summary: String,
    pub publishable_body: String,
    pub verdict_recommendation: VerdictRecommendation,
    pub severity: ReviewSeverity,
    #[serde(default)]
    pub findings: Vec<ReviewFinding>,
    #[serde(default)]
    pub inline_comments: Vec<ReviewInlineComment>,
    #[serde(default)]
    pub raw_output: String,
    #[serde(default)]
    pub model_label: String,
    #[serde(default)]
    pub generated_at: String,
    #[serde(default)]
    pub reviewed_head_sha: String,
    #[serde(default)]
    pub diff_was_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_mode: Option<ReviewContextMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ReviewSource>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewSubmitEvent {
    Approve,
    RequestChanges,
}

impl ReviewSubmitEvent {
    pub fn label(self) -> &'static str {
        match self {
            Self::Approve => "Approve",
            Self::RequestChanges => "Request changes",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscriptKind {
    Prompt,
    Status,
    Thought,
    Check { target: Option<String> },
    Finding { severity: Option<ReviewSeverity> },
    Summary,
    Output,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptEntry {
    pub kind: TranscriptKind,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub pull_request_details: usize,
    pub pull_request_diffs: usize,
    pub generated_reviews: usize,
    pub cached_repos: usize,
    pub cached_worktrees: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorLogEntry {
    pub id: u64,
    pub context: String,
    pub message: String,
    pub timestamp: String,
}

// ---------------------------------------------------------------------------
// Remote reviewer server DTOs (`/api/v1`, camelCase on the wire)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteReviewStatus {
    Queued,
    Reviewing,
    Ready,
    Stale,
    Failed,
    #[default]
    None,
}

impl RemoteReviewStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Reviewing => "reviewing",
            Self::Ready => "ready",
            Self::Stale => "stale",
            Self::Failed => "failed",
            Self::None => "none",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Reviewing => "Reviewing",
            Self::Ready => "Ready",
            Self::Stale => "Stale",
            Self::Failed => "Failed",
            Self::None => "Not reviewed",
        }
    }

    pub fn is_in_progress(self) -> bool {
        matches!(self, Self::Queued | Self::Reviewing)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteInboxItem {
    pub summary: GitHubPullRequestSummary,
    #[serde(default)]
    pub head_sha: String,
    #[serde(default)]
    pub review_status: RemoteReviewStatus,
    #[serde(default)]
    pub last_reviewed_sha: Option<String>,
    #[serde(default)]
    pub finding_count: u32,
    #[serde(default)]
    pub high_or_critical_count: u32,
    #[serde(default)]
    pub verdict_recommendation: Option<VerdictRecommendation>,
    #[serde(default)]
    pub has_session: bool,
    #[serde(default)]
    pub review_error: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

impl RemoteInboxItem {
    pub fn key(&self) -> String {
        self.summary.key()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteInboxResponse {
    #[serde(default)]
    pub items: Vec<RemoteInboxItem>,
}

/// Wire form of a transcript entry: `{ kind, target, severity, text }`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTranscriptEntry {
    pub kind: String,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub text: String,
}

impl RemoteTranscriptEntry {
    pub fn to_transcript_entry(&self) -> TranscriptEntry {
        let kind = match self.kind.trim().to_ascii_lowercase().as_str() {
            "prompt" => TranscriptKind::Prompt,
            "thought" | "thinking" => TranscriptKind::Thought,
            "check" | "tool" | "tool_use" => TranscriptKind::Check {
                target: self
                    .target
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string),
            },
            "finding" => TranscriptKind::Finding {
                severity: self.severity.as_deref().and_then(ReviewSeverity::parse),
            },
            "summary" => TranscriptKind::Summary,
            "output" => TranscriptKind::Output,
            _ => TranscriptKind::Status,
        };
        TranscriptEntry {
            kind,
            text: self.text.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FollowUpRole {
    #[default]
    User,
    Assistant,
}

/// Where a follow-up message was produced. The server may label its own
/// messages either `"remote"` or `"server"`; both map to [`FollowUpOrigin::Remote`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FollowUpOrigin {
    #[default]
    #[serde(rename = "remote", alias = "server")]
    Remote,
    #[serde(rename = "local")]
    Local,
}

/// Where the desktop app sends the next follow-up prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpTarget {
    /// Durable Pi RPC session on the remote server (`POST /follow-up`).
    #[default]
    RemoteSession,
    /// Local `pi --fork <remote.jsonl>` inside a read-only worktree.
    LocalFork,
}

impl FollowUpTarget {
    pub fn label(self) -> &'static str {
        match self {
            Self::RemoteSession => "Remote session",
            Self::LocalFork => "Local fork",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowUpMessage {
    pub id: String,
    #[serde(default)]
    pub role: FollowUpRole,
    #[serde(default)]
    pub origin: FollowUpOrigin,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardedFinding {
    pub file_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_end: Option<u32>,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub discarded_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePrBundle {
    pub details: GitHubPullRequestDetails,
    #[serde(default)]
    pub review_status: RemoteReviewStatus,
    #[serde(default)]
    pub last_reviewed_sha: Option<String>,
    #[serde(default)]
    pub review_error: Option<String>,
    #[serde(default)]
    pub review: Option<GeneratedReview>,
    #[serde(default)]
    pub transcript: Vec<RemoteTranscriptEntry>,
    #[serde(default)]
    pub follow_ups: Vec<FollowUpMessage>,
    #[serde(default)]
    pub has_session: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discarded_findings: Vec<DiscardedFinding>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHealthResponse {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub watcher_active: bool,
    #[serde(default)]
    pub authenticated_user: Option<String>,
    #[serde(default)]
    pub oauth_configured: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOAuthInitResponse {
    #[serde(default)]
    pub oauth_configured: bool,
    #[serde(default)]
    pub login_id: Option<String>,
    #[serde(default)]
    pub authorize_url: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteOAuthPollStatus {
    #[default]
    Pending,
    Complete,
    Error,
}

#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOAuthPollResponse {
    #[serde(default)]
    pub status: RemoteOAuthPollStatus,
    #[serde(default)]
    pub session_token: Option<String>,
    #[serde(default)]
    pub github_login: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

impl std::fmt::Debug for RemoteOAuthPollResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteOAuthPollResponse")
            .field("status", &self.status)
            .field("session_token", &self.session_token.as_ref().map(|_| "<redacted>"))
            .field("github_login", &self.github_login)
            .field("error", &self.error)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTokenLoginResponse {
    pub session_token: String,
    pub github_login: String,
}

impl std::fmt::Debug for RemoteTokenLoginResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteTokenLoginResponse")
            .field("session_token", &"<redacted>")
            .field("github_login", &self.github_login)
            .finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMeResponse {
    pub github_login: String,
    #[serde(default)]
    pub watcher_active: bool,
    #[serde(default)]
    pub poll_interval_secs: u64,
    #[serde(default)]
    pub tracked_pr_count: u64,
    #[serde(default)]
    pub ready_review_count: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFollowUpResponse {
    pub follow_up_id: String,
    #[serde(default)]
    pub status: String,
}

/// Generic `202 Accepted` body: `{ "status": "queued" | "syncing" }`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatusResponse {
    #[serde(default)]
    pub status: String,
}

/// `mode` of `POST /follow-up`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpMode {
    #[default]
    FollowUp,
    Steer,
}

/// The 7 Server-Sent Events streamed by `GET /api/v1/events`.
#[derive(Clone, Debug, PartialEq)]
pub enum RemoteServerEvent {
    InboxUpdated,
    PrStatus {
        repo: String,
        number: u64,
        review_status: RemoteReviewStatus,
        head_sha: Option<String>,
        error: Option<String>,
    },
    Transcript {
        repo: String,
        number: u64,
        entry: RemoteTranscriptEntry,
    },
    FollowUpDelta {
        repo: String,
        number: u64,
        follow_up_id: String,
        delta: String,
    },
    FollowUpDone {
        repo: String,
        number: u64,
        follow_up_id: String,
        message: FollowUpMessage,
    },
    ReviewReady {
        repo: String,
        number: u64,
        head_sha: Option<String>,
    },
    ReviewFailed {
        repo: String,
        number: u64,
        error: Option<String>,
    },
}

impl RemoteServerEvent {
    /// `owner/repo#number` for PR-scoped events, `None` for `inbox_updated`.
    pub fn pr_key(&self) -> Option<String> {
        match self {
            Self::InboxUpdated => None,
            Self::PrStatus { repo, number, .. }
            | Self::Transcript { repo, number, .. }
            | Self::FollowUpDelta { repo, number, .. }
            | Self::FollowUpDone { repo, number, .. }
            | Self::ReviewReady { repo, number, .. }
            | Self::ReviewFailed { repo, number, .. } => Some(format!("{repo}#{number}")),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RemoteConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Error(String),
}

impl RemoteConnectionState {
    pub fn is_connected(&self) -> bool {
        matches!(self, Self::Connected)
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::Connecting => "Connecting…",
            Self::Connected => "Connected",
            Self::Error(err) => err.as_str(),
        }
    }
}
