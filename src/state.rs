use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use rune::{Image, ImageCache, TextEdit, Tx, Waker};
use rune_kit::diff::{self, Annotation, DiffMode, DiffState, FileDiff, LineRange, LineRef, Side};
use rune_kit::shell::PaneState;
use rune_kit::toast_stack::{ToastEffect, ToastEvent, ToastStack};
use rune_kit::{FileNode, FileTree, TreeModel};

use crate::agent::{
    cached_models_if_fresh, default_model_for_agent, generate_review_streaming_with_context,
    list_agent_availability, list_available_models, list_available_models_preview,
    run_local_followup_with_fork_cancellable, LocalFollowUpEvent,
};
use crate::github::{
    check_auth_status, extract_markdown_image_urls, fetch_github_asset_bytes,
    get_local_gh_token, get_pull_request_details_cancellable, get_pull_request_diff_with_fallback_cancellable,
    list_review_requests, publish_finding, publish_inline_comment, rewrite_github_asset_urls,
    search_pull_requests, start_github_login_streaming, submit_review, SubmitReviewOutcome,
};
use crate::model::{
    AgentAvailability, AppSettings, CacheStats, ChangedFile, CodeAgent, DiscardedFinding,
    ErrorLogEntry, GeneratedReview, GitHubAuthState, GitHubPullRequestDetails,
    GitHubPullRequestReview, GitHubPullRequestReviewRequest, GitHubPullRequestReviewThread,
    GitHubPullRequestSummary, GitHubThreadComment, InboxFilter, ModelListResult, ModelOption,
    ReviewContextMode, ReviewFinding, ReviewFindingPublication, ReviewRequestType, ReviewSeverity,
    ReviewSource, ReviewSubmitEvent, SearchMode, Tone, TranscriptEntry, TranscriptKind,
    VerdictRecommendation,
};
use crate::model::{
    FollowUpMessage, FollowUpMode, FollowUpOrigin, FollowUpRole, FollowUpTarget,
    RemoteConnectionState, RemoteHealthResponse, RemoteInboxItem, RemoteMeResponse,
    RemoteOAuthPollStatus, RemotePrBundle, RemoteReviewStatus, RemoteServerEvent,
    RemoteTokenLoginResponse,
};
use crate::policy::{
    discarded_from_finding, filter_discarded_findings, merge_discarded_findings,
    reconcile_published_findings,
};
use crate::remote::{
    normalize_base_url, RemoteClient, RemoteError, RemoteStreamStatus, DEFAULT_REMOTE_SERVER_URL,
};
use crate::storage::{
    clear_all_caches, export_review_to_file, load_app_settings, load_cache_stats,
    load_panel_layout, now_iso_timestamp, save_app_settings, save_app_settings_async,
    save_panel_layout_async, DiscardedFindingsStore, PanelLayoutState, PullRequestCache,
    ReviewStore, INSPECTOR_DEFAULT_WIDTH, INSPECTOR_MAX_WIDTH, INSPECTOR_MIN_WIDTH,
    SIDEBAR_DEFAULT_WIDTH, SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    #[default]
    Workspace,
    Settings,
    Onboarding,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkspaceTab {
    Overview,
    #[default]
    Changes,
    Review,
}

impl WorkspaceTab {
    pub const ALL: [Self; 3] = [Self::Overview, Self::Changes, Self::Review];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Changes => "Changes",
            Self::Review => "AI Review",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InspectorTab {
    #[default]
    Files,
    Findings,
    Reviewers,
}

impl InspectorTab {
    pub const ALL: [Self; 3] = [Self::Files, Self::Findings, Self::Reviewers];

    pub fn label(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Findings => "Findings",
            Self::Reviewers => "Reviewers",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingDiffJump {
    pub path: String,
    pub target_line: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FindingFilter {
    #[default]
    All,
    Actionable,
    CriticalHigh,
    Published,
}

impl FindingFilter {
    pub const ALL: [Self; 4] = [
        Self::All,
        Self::Actionable,
        Self::CriticalHigh,
        Self::Published,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Actionable => "Actionable",
            Self::CriticalHigh => "Critical & High",
            Self::Published => "Published",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ActiveModal {
    #[default]
    None,
    ConfirmSubmitReview {
        event: ReviewSubmitEvent,
    },
    ConfirmClearCache,
    ConfirmDiscardSettings,
    InstructionEditor {
        index: Option<usize>,
    },
    ErrorLog,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Agent,
    Workspace,
    Instructions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastClickAction {
    #[default]
    Dismiss,
    OpenErrorLog,
    OpenReviewTab,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToastItem {
    pub tone: Tone,
    pub title: String,
    pub description: Option<String>,
    pub action: ToastClickAction,
}

#[derive(Clone, Debug, Default)]
pub struct FileMeta {
    pub path: String,
    pub file_idx: usize,
    pub additions: u32,
    pub deletions: u32,
    pub findings_count: usize,
}

#[derive(Clone, Debug)]
pub enum InlineComposerTarget {
    NewComment { file_idx: usize, range: LineRange },
    EditFinding { finding_id: String },
}

pub enum BackgroundMsg {
    StartupMetaLoaded {
        agents: Vec<AgentAvailability>,
        cache_stats: CacheStats,
    },
    AuthChecked(GitHubAuthState),
    AuthLoginLine(String),
    AgentStatusRefreshed {
        agents: Vec<AgentAvailability>,
        models: ModelListResult,
    },
    ModelsLoaded {
        agent: CodeAgent,
        result: ModelListResult,
    },
    InboxLoaded {
        result: Result<Vec<GitHubPullRequestSummary>, String>,
        quiet: bool,
    },
    PeriodicInboxTick,
    SearchCompleted {
        query: String,
        result: Result<Vec<GitHubPullRequestSummary>, String>,
    },
    PrDetailsLoaded {
        repo: String,
        number: u64,
        result: Result<GitHubPullRequestDetails, String>,
        saved_review: Option<GeneratedReview>,
        expect_diff: bool,
    },
    PrDiffLoaded {
        repo: String,
        number: u64,
        diff: String,
        diff_error: Option<String>,
    },
    ReviewProgress {
        gen_id: u64,
        key: String,
        entry: TranscriptEntry,
        raw_len: usize,
    },
    ReviewFinished {
        gen_id: u64,
        key: String,
        result: Result<GeneratedReview, String>,
    },
    FindingPublished {
        key: String,
        head_sha: String,
        finding_id: String,
        review_snapshot: GeneratedReview,
        result: Result<ReviewFindingPublication, String>,
    },
    InlineCommentPublished {
        key: String,
        file_path: String,
        line: u32,
        body: String,
        result: Result<Option<String>, String>,
    },
    ReviewSubmitted {
        key: String,
        head_sha: String,
        event: ReviewSubmitEvent,
        review_snapshot: Option<GeneratedReview>,
        result: Result<SubmitReviewOutcome, String>,
    },
    ImageLoaded {
        url: String,
        result: Result<Vec<u8>, String>,
    },
    ReviewExported(Result<PathBuf, String>),
    CacheCleared(Result<CacheStats, String>),

    // Remote reviewer server
    RemoteHealthChecked {
        base_url: String,
        result: Result<RemoteHealthResponse, String>,
    },
    RemoteOAuthStarted {
        attempt: u64,
        authorize_url: String,
    },
    RemoteAuthCompleted {
        attempt: u64,
        base_url: String,
        result: Result<RemoteTokenLoginResponse, String>,
    },
    RemoteMeLoaded {
        generation: u64,
        result: Result<RemoteMeResponse, RemoteError>,
    },
    RemoteSseStatus {
        generation: u64,
        status: RemoteStreamStatus,
    },
    RemoteSseEvent {
        generation: u64,
        event: RemoteServerEvent,
    },
    RemoteInboxLoaded {
        generation: u64,
        quiet: bool,
        result: Result<Vec<RemoteInboxItem>, RemoteError>,
    },
    RemotePrBundleLoaded {
        generation: u64,
        repo: String,
        number: u64,
        result: Result<RemotePrBundle, RemoteError>,
    },
    RemoteActionDone {
        generation: u64,
        action: RemoteAction,
        result: Result<String, RemoteError>,
    },
    FollowUpAccepted {
        key: String,
        pending_id: String,
        text: String,
        mode: FollowUpMode,
        result: Result<crate::model::RemoteFollowUpResponse, RemoteError>,
    },
    LocalFollowUpProgress {
        run: u64,
        key: String,
        event: LocalFollowUpEvent,
    },
    LocalFollowUpFinished {
        run: u64,
        key: String,
        result: Result<String, String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteAction {
    Sync,
    ReReview { key: String },
}

pub struct AppState {
    // Shell & layout panes
    pub screen: Screen,
    pub sidebar: PaneState,
    pub inspector: PaneState,
    pub last_saved_panel_layout: PanelLayoutState,
    pub active_tab: WorkspaceTab,
    pub inspector_tab: InspectorTab,
    pub activity_drawer_open: bool,

    // Settings & Onboarding
    pub settings: AppSettings,
    pub settings_export_dir_edit: TextEdit,
    pub settings_model_edit: TextEdit,
    pub instruction_name_edit: TextEdit,
    pub instruction_body_edit: TextEdit,
    pub instruction_editor_read_mode: bool,
    pub selected_instruction_id: Option<String>,
    pub instruction_select_open: bool,
    pub review_menu_open: bool,
    pub onboarding_step: usize,
    pub settings_tab: SettingsTab,
    pub settings_model_filter_edit: TextEdit,
    pub settings_model_provider_filter: Option<String>,
    pub login_output: Vec<String>,

    // Auth & Agent state
    pub auth: GitHubAuthState,
    pub auth_loading: bool,
    pub agents: Vec<AgentAvailability>,
    pub models: Vec<ModelOption>,
    pub models_warning: Option<String>,
    pub models_loading: bool,

    // Inbox & Search
    pub inbox_prs: Vec<GitHubPullRequestSummary>,
    pub search_results: Option<Vec<GitHubPullRequestSummary>>,
    pub inbox_loading: bool,
    pub inbox_fetch_in_flight: bool,
    pub periodic_tick_pending: Arc<AtomicBool>,
    pub inbox_error: Option<String>,
    pub search_loading: bool,
    pub inbox_filter: InboxFilter,
    pub search_mode: SearchMode,
    pub search_edit: TextEdit,
    pub selected_repo_filter: Option<String>,
    pub selected_author_filter: Option<String>,
    pub selected_reviewer_filter: Option<String>,
    pub collapsed_repo_sections: HashSet<String>,
    pub selected_pr_key: Option<String>,
    pub selected_pr_summary: Option<GitHubPullRequestSummary>,

    // Active Pull Request & Diff
    pub pr_loading: bool,
    pub diff_loading: bool,
    pub pr_error: Option<String>,
    pub pr_load_cancel: Option<Arc<AtomicBool>>,
    pub active_pr: Option<GitHubPullRequestDetails>,
    pub diff: DiffState,
    pub pending_diff: Option<(String, String, Option<String>)>,
    pub pending_diff_jump: Option<PendingDiffJump>,
    pub parsed_diff_cache: HashMap<String, Vec<FileDiff>>,
    pub parsed_diff_order: VecDeque<String>,
    pub file_tree: TreeModel<FileNode<FileMeta>>,
    pub active_visible_diff_path: Option<String>,
    pub pr_file_finding_counts: Vec<usize>,
    pub diff_file_finding_counts: Vec<usize>,
    pub finding_idx_by_id: HashMap<String, usize>,
    pub image_cache: Option<ImageCache>,
    pub loaded_images: Arc<HashMap<String, Image>>,
    pub loading_image_urls: HashSet<String>,

    // AI Review & Streaming
    pub active_review: Option<GeneratedReview>,
    pub review_generating_key: Option<String>,
    pub review_generation_id: u64,
    pub review_cancel_flag: Option<Arc<AtomicBool>>,
    pub review_generation_error: Option<String>,
    pub review_transcript: Vec<TranscriptEntry>,
    pub review_stream_bytes: usize,
    pub finding_filter: FindingFilter,
    pub review_body_edit: TextEdit,
    pub review_finding_edit: Option<(String, TextEdit)>,
    pub publishing_finding_ids: Vec<String>,
    pub submitting_review: bool,

    // Inline Diff Composer / Editor
    pub inline_composer: Option<InlineComposerTarget>,
    pub inline_comment_edit: TextEdit,
    pub inline_submitting: bool,

    // Modals, Toasts, Cache & Diagnostics
    pub modal: ActiveModal,
    pub toast_stack: ToastStack<ToastItem>,
    pub toast_heights: HashMap<u64, f32>,
    pub cache_stats: CacheStats,
    pub error_log: Vec<ErrorLogEntry>,
    pub next_error_id: u64,

    // Remote reviewer server (opt-in; local gh mode is the fallback)
    pub remote_server_url_edit: TextEdit,
    pub remote_connection: RemoteConnectionState,
    pub remote_me: Option<RemoteMeResponse>,
    pub remote_health: Option<RemoteHealthResponse>,
    pub remote_auth_busy: bool,
    pub remote_auth_status: Option<String>,
    pub remote_auth_error: Option<String>,
    pub remote_oauth_cancel: Option<Arc<AtomicBool>>,
    pub remote_auth_attempt: u64,
    pub remote_sse_stop: Option<Arc<AtomicBool>>,
    pub remote_sse_generation: u64,
    pub remote_sse_had_connection: bool,
    pub remote_inbox_by_key: HashMap<String, RemoteInboxItem>,
    pub active_pr_remote_status: RemoteReviewStatus,
    pub active_pr_has_remote_session: bool,
    pub active_pr_remote_review_error: Option<String>,
    pub active_pr_remote_review: Option<GeneratedReview>,
    pub active_pr_discarded_findings: Vec<DiscardedFinding>,
    pub local_reviewed_pr_keys: HashSet<String>,

    // Follow-up conversation (remote session or local fork)
    pub active_follow_ups: Vec<FollowUpMessage>,
    pub follow_up_edit: TextEdit,
    pub follow_up_sending: bool,
    pub follow_up_streaming_id: Option<String>,
    pub follow_up_streaming_text: String,
    pub follow_up_status: Option<String>,
    pub follow_up_cancel_flag: Option<Arc<AtomicBool>>,
    pub follow_up_local_run: Option<u64>,
    pub follow_up_seq: u64,

    // Background communication
    pub bg_tx: Sender<BackgroundMsg>,
    pub bg_rx: Receiver<BackgroundMsg>,
    pub waker: Option<Waker>,
    pub is_headless_scene: bool,
}

impl Default for AppState {
    fn default() -> Self {
        let (bg_tx, bg_rx) = mpsc::channel();
        let mut settings = load_app_settings();
        let screen = if settings.onboarding_complete {
            Screen::Workspace
        } else {
            // Fresh installs default to the recommended Cloud Pre-review + Local mode.
            settings.remote_enabled = true;
            Screen::Onboarding
        };

        let initial_models = list_available_models_preview(settings.code_agent);
        let settings_export_dir_edit = TextEdit::new(
            settings
                .review_export_directory
                .clone()
                .unwrap_or_default(),
        );
        let settings_model_edit =
            TextEdit::new(settings.model.clone().unwrap_or_default());
        let selected_instruction_id = settings.custom_instructions.first().map(|i| i.id.clone());
        let remote_server_url_edit =
            TextEdit::new(settings.remote_server_url.clone().unwrap_or_default());

        let layout = load_panel_layout();
        let mut sidebar = PaneState::new(SIDEBAR_DEFAULT_WIDTH)
            .range(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
            .with_width(layout.sidebar_width as f32);
        if !layout.sidebar_open {
            sidebar = sidebar.collapsed();
        }
        let mut inspector = PaneState::new(INSPECTOR_DEFAULT_WIDTH)
            .range(INSPECTOR_MIN_WIDTH, INSPECTOR_MAX_WIDTH)
            .with_width(layout.inspector_width as f32);
        if !layout.inspector_open {
            inspector = inspector.collapsed();
        }

        Self {
            screen,
            sidebar,
            inspector,
            last_saved_panel_layout: layout,
            active_tab: WorkspaceTab::Overview,
            inspector_tab: InspectorTab::Reviewers,
            activity_drawer_open: false,

            settings,
            settings_export_dir_edit,
            settings_model_edit,
            instruction_name_edit: TextEdit::new(""),
            instruction_body_edit: TextEdit::new(""),
            instruction_editor_read_mode: false,
            selected_instruction_id,
            instruction_select_open: false,
            review_menu_open: false,
            onboarding_step: 0,
            settings_tab: SettingsTab::General,
            settings_model_filter_edit: TextEdit::new(""),
            settings_model_provider_filter: None,
            login_output: Vec::new(),

            auth: GitHubAuthState {
                cli_installed: true,
                authenticated: false,
                username: None,
                error: None,
            },
            auth_loading: true,
            agents: Vec::new(),
            models: initial_models.models,
            models_warning: initial_models.warning,
            models_loading: false,

            inbox_prs: Vec::new(),
            search_results: None,
            inbox_loading: true,
            inbox_fetch_in_flight: false,
            periodic_tick_pending: Arc::new(AtomicBool::new(false)),
            inbox_error: None,
            search_loading: false,
            inbox_filter: InboxFilter::All,
            search_mode: SearchMode::Smart,
            search_edit: TextEdit::new(""),
            selected_repo_filter: None,
            selected_author_filter: None,
            selected_reviewer_filter: None,
            collapsed_repo_sections: HashSet::new(),
            selected_pr_key: None,
            selected_pr_summary: None,

            pr_loading: false,
            diff_loading: false,
            pr_error: None,
            pr_load_cancel: None,
            active_pr: None,
            diff: DiffState::default(),
            pending_diff: None,
            pending_diff_jump: None,
            parsed_diff_cache: HashMap::new(),
            parsed_diff_order: VecDeque::new(),
            file_tree: FileTree::new().build(std::iter::empty::<(&str, FileMeta)>()),
            active_visible_diff_path: None,
            pr_file_finding_counts: Vec::new(),
            diff_file_finding_counts: Vec::new(),
            finding_idx_by_id: HashMap::new(),
            image_cache: None,
            loaded_images: Arc::new(HashMap::new()),
            loading_image_urls: HashSet::new(),

            active_review: None,
            review_generating_key: None,
            review_generation_id: 0,
            review_cancel_flag: None,
            review_generation_error: None,
            review_transcript: Vec::new(),
            review_stream_bytes: 0,
            finding_filter: FindingFilter::All,
            review_body_edit: TextEdit::new(""),
            review_finding_edit: None,
            publishing_finding_ids: Vec::new(),
            submitting_review: false,

            inline_composer: None,
            inline_comment_edit: TextEdit::new(""),
            inline_submitting: false,

            modal: ActiveModal::None,
            toast_stack: ToastStack::default(),
            toast_heights: HashMap::new(),
            cache_stats: CacheStats::default(),
            error_log: Vec::new(),
            next_error_id: 1,

            remote_server_url_edit,
            remote_connection: RemoteConnectionState::Disconnected,
            remote_me: None,
            remote_health: None,
            remote_auth_busy: false,
            remote_auth_status: None,
            remote_auth_error: None,
            remote_oauth_cancel: None,
            remote_auth_attempt: 0,
            remote_sse_stop: None,
            remote_sse_generation: 0,
            remote_sse_had_connection: false,
            remote_inbox_by_key: HashMap::new(),
            active_pr_remote_status: RemoteReviewStatus::None,
            active_pr_has_remote_session: false,
            active_pr_remote_review_error: None,
            active_pr_remote_review: None,
            active_pr_discarded_findings: Vec::new(),
            local_reviewed_pr_keys: HashSet::new(),

            active_follow_ups: Vec::new(),
            follow_up_edit: TextEdit::new(""),
            follow_up_sending: false,
            follow_up_streaming_id: None,
            follow_up_streaming_text: String::new(),
            follow_up_status: None,
            follow_up_cancel_flag: None,
            follow_up_local_run: None,
            follow_up_seq: 0,

            bg_tx,
            bg_rx,
            waker: None,
            is_headless_scene: false,
        }
    }
}

impl AppState {
    fn default_toast_action(tone: Tone, title: &str) -> ToastClickAction {
        if matches!(tone, Tone::Error | Tone::Danger) {
            ToastClickAction::OpenErrorLog
        } else if title == "AI review ready" {
            ToastClickAction::OpenReviewTab
        } else {
            ToastClickAction::Dismiss
        }
    }

    fn toast_duration_secs(tone: Tone) -> Option<f64> {
        match tone {
            Tone::Error | Tone::Danger => Some(8.0),
            Tone::Warning => Some(6.0),
            Tone::Success | Tone::Info => Some(4.5),
        }
    }

    fn prune_toast_heights(&mut self) {
        let live: HashSet<u64> = self.toast_stack.entries().iter().map(|e| e.id).collect();
        self.toast_heights.retain(|id, _| live.contains(id));
    }

    fn apply_toast_effects(
        &mut self,
        effects: impl IntoIterator<Item = ToastEffect>,
        tx: &mut Tx,
    ) {
        let mut removed = false;
        for effect in effects {
            match effect {
                ToastEffect::Closed(_) => removed = true,
                ToastEffect::WakeAt(due) => tx.wake_at(due),
                ToastEffect::Pulse(_) => {}
            }
        }
        if removed {
            self.prune_toast_heights();
        }
    }

    pub fn push_toast(
        &mut self,
        tone: Tone,
        title: impl Into<String>,
        description: Option<String>,
        tx: &mut Tx,
    ) {
        self.push_toast_with_duration(tone, title, description, Self::toast_duration_secs(tone), tx);
    }

    pub fn push_toast_with_duration(
        &mut self,
        tone: Tone,
        title: impl Into<String>,
        description: Option<String>,
        secs: Option<f64>,
        tx: &mut Tx,
    ) {
        let title = title.into();
        let action = Self::default_toast_action(tone, &title);
        let key = format!(
            "{tone:?}:{title}:{}",
            description.as_deref().unwrap_or("")
        );
        let options = ToastItem {
            tone,
            title,
            description,
            action,
        };
        let effects = self.toast_stack.step(ToastEvent::Shown {
            key,
            options,
            secs,
            now: tx.clock(),
        });
        self.apply_toast_effects(effects, tx);
    }

    pub fn dismiss_toast(&mut self, id: u64, tx: &mut Tx) {
        let effects = self.toast_stack.step(ToastEvent::Dismissed {
            id: Some(id),
            now: tx.clock(),
        });
        self.toast_heights.remove(&id);
        self.apply_toast_effects(effects, tx);
    }

    pub fn trigger_toast_press(&mut self, id: u64, action: ToastClickAction, tx: &mut Tx) {
        match action {
            ToastClickAction::OpenErrorLog => {
                self.modal = ActiveModal::ErrorLog;
            }
            ToastClickAction::OpenReviewTab => {
                self.active_tab = WorkspaceTab::Review;
            }
            ToastClickAction::Dismiss => {}
        }
        self.dismiss_toast(id, tx);
    }

    pub fn set_toast_hover(&mut self, hovered: bool, tx: &mut Tx) {
        let event = if hovered {
            ToastEvent::PointerOver { now: tx.clock() }
        } else {
            ToastEvent::PointerLeft { now: tx.clock() }
        };
        let effects = self.toast_stack.step(event);
        self.apply_toast_effects(effects, tx);
    }

    pub fn collapse_toast_stack_on_escape(&mut self, tx: &mut Tx) -> bool {
        if !self.toast_stack.stack().expanded() {
            return false;
        }
        let effects = self.toast_stack.step(ToastEvent::Escape { now: tx.clock() });
        self.apply_toast_effects(effects, tx);
        true
    }

    pub fn tick_toasts(&mut self, tx: &mut Tx) -> bool {
        let before = self.toast_stack.entries().len();
        let effects = self.toast_stack.step(ToastEvent::Tick { now: tx.clock() });
        self.apply_toast_effects(effects, tx);
        self.toast_stack.entries().len() != before
    }

    pub fn estimated_toast_height(item: &ToastItem) -> f32 {
        let mut h = 24.0 + 20.0;
        if item.title.chars().count() > 30 {
            h += 18.0;
        }
        if let Some(desc) = &item.description {
            let lines = ((desc.chars().count() as f32) / 34.0).ceil().max(1.0);
            h += 3.0 + lines * 16.0;
        }
        if item.action != ToastClickAction::Dismiss {
            h += 28.0;
        }
        h
    }

    pub fn toast_height(&self, id: u64) -> f32 {
        if let Some(&h) = self.toast_heights.get(&id) {
            return h;
        }
        self.toast_stack
            .entries()
            .iter()
            .find(|e| e.id == id)
            .map(|e| Self::estimated_toast_height(&e.options))
            .unwrap_or(56.0)
    }

    pub fn record_toast_height(&mut self, id: u64, height: f32) {
        if !height.is_finite() || height <= 1.0 {
            return;
        }
        let prev = self.toast_heights.get(&id).copied().unwrap_or(0.0);
        if (prev - height).abs() > 0.5 {
            self.toast_heights.insert(id, height);
        }
    }

    pub fn log_error(&mut self, context: impl Into<String>, message: impl Into<String>) {
        let context = context.into();
        let message = message.into();
        let timestamp = now_iso_timestamp();
        if let Some(latest) = self.error_log.first_mut()
            && latest.context == context
            && latest.message == message
        {
            latest.timestamp = timestamp;
            return;
        }
        let id = self.next_error_id;
        self.next_error_id += 1;
        self.error_log.insert(
            0,
            ErrorLogEntry {
                id,
                context,
                message,
                timestamp,
            },
        );
        if self.error_log.len() > 50 {
            self.error_log.truncate(50);
        }
    }

    pub fn spawn_bg<F>(&self, job: F)
    where
        F: FnOnce(Sender<BackgroundMsg>, Option<Waker>) + Send + 'static,
    {
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        thread::spawn(move || {
            job(tx, waker);
        });
    }

    pub fn start_bootstrap(&mut self) {
        if self.is_headless_scene {
            return;
        }
        self.auth_loading = true;
        self.inbox_loading = true;
        self.models_loading = true;
        let active_agent = self.settings.code_agent;

        // 1. Check GitHub auth independently
        self.spawn_bg(|tx, waker| {
            let auth = check_auth_status();
            let _ = tx.send(BackgroundMsg::AuthChecked(auth));
            if let Some(w) = waker {
                w();
            }
        });

        // 2. Load local agent availability + cache stats off the UI thread
        self.spawn_bg(|tx, waker| {
            let agents = list_agent_availability();
            let cache_stats = load_cache_stats();
            let _ = tx.send(BackgroundMsg::StartupMetaLoaded {
                agents,
                cache_stats,
            });
            if let Some(w) = waker {
                w();
            }
        });

        // 3. Populate full CLI models concurrently
        self.spawn_bg(move |tx, waker| {
            let result = list_available_models(active_agent);
            let _ = tx.send(BackgroundMsg::ModelsLoaded {
                agent: active_agent,
                result,
            });
            if let Some(w) = waker {
                w();
            }
        });

        // 4. Connect the remote event stream (when configured) and fetch the PR
        //    review inbox without waiting for auth/models CLI checks. Remote
        //    failures fall back to the local `gh` inbox.
        self.start_remote_sse();
        self.spawn_inbox_fetch(false);
        self.start_periodic_inbox_refresh();
    }

    fn start_periodic_inbox_refresh(&self) {
        if self.is_headless_scene {
            return;
        }
        let pending = self.periodic_tick_pending.clone();
        self.spawn_bg(move |tx, waker| {
            const PERIODIC_INBOX_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);
            loop {
                std::thread::sleep(PERIODIC_INBOX_INTERVAL);
                if pending.swap(true, Ordering::Relaxed) {
                    // A previous tick has not been drained yet (e.g. window hidden or asleep);
                    // coalesce instead of queueing a backlog.
                    continue;
                }
                if tx.send(BackgroundMsg::PeriodicInboxTick).is_err() {
                    return;
                }
                if let Some(w) = &waker {
                    w();
                }
            }
        });
    }

    pub fn refresh_inbox(&mut self) {
        self.inbox_loading = true;
        self.inbox_error = None;
        self.search_results = None;
        self.spawn_inbox_fetch(false);
    }

    /// Fetches the inbox from the remote server when configured, otherwise (or
    /// on remote failure when not `quiet`) from the local GitHub CLI.
    fn spawn_inbox_fetch(&mut self, quiet: bool) {
        if self.is_headless_scene {
            return;
        }
        if quiet && (self.inbox_fetch_in_flight || self.inbox_loading) {
            return;
        }
        self.inbox_fetch_in_flight = true;
        if let Some(client) = self.remote_client() {
            let generation = self.remote_sse_generation;
            self.spawn_bg(move |tx, waker| {
                if !quiet {
                    // Ask the server watcher to poll GitHub immediately so manual
                    // reloads pick up brand-new PRs without waiting for the next tick.
                    let _ = client.trigger_sync();
                }
                let result = client.fetch_inbox();
                let failed = result.is_err();
                let _ = tx.send(BackgroundMsg::RemoteInboxLoaded {
                    generation,
                    quiet,
                    result,
                });
                if let Some(w) = &waker {
                    w();
                }
                if failed && !quiet {
                    let res = list_review_requests();
                    let _ = tx.send(BackgroundMsg::InboxLoaded {
                        result: res,
                        quiet: false,
                    });
                    if let Some(w) = &waker {
                        w();
                    }
                }
            });
            return;
        }
        self.spawn_bg(move |tx, waker| {
            let res = list_review_requests();
            let _ = tx.send(BackgroundMsg::InboxLoaded { result: res, quiet });
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn run_search(&mut self) {
        let query = self.search_edit.text.trim().to_string();
        if query.is_empty() {
            self.search_results = None;
            return;
        }
        let mode = self.search_mode;
        self.search_loading = true;
        self.spawn_bg(move |tx, waker| {
            let result = search_pull_requests(&query, mode);
            let _ = tx.send(BackgroundMsg::SearchCompleted { query, result });
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn select_pull_request(&mut self, repo: &str, number: u64, force_refresh: bool) {
        if let Some(flag) = self.pr_load_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }

        let key = format!("{repo}#{number}");
        if self.selected_pr_key.as_deref() != Some(key.as_str()) {
            self.reset_active_remote_state();
        }
        self.selected_pr_key = Some(key.clone());
        self.spawn_remote_pr_bundle(repo, number);
        self.selected_pr_summary = self
            .search_results
            .as_deref()
            .into_iter()
            .flatten()
            .chain(self.inbox_prs.iter())
            .find(|p| p.repo == repo && p.number == number)
            .cloned();
        self.pr_error = None;
        self.pending_diff = None;
        self.pending_diff_jump = None;
        self.review_menu_open = false;
        self.inline_composer = None;
        self.review_finding_edit = None;
        self.review_generation_error = None;

        let mut stale_details_for_refresh: Option<GitHubPullRequestDetails> = None;
        let mut stale_has_diff = false;

        if !force_refresh && !self.is_headless_scene {
            let inbox_updated_at = self
                .selected_pr_summary
                .as_ref()
                .map(|p| p.updated_at.as_str());

            let cache = PullRequestCache::default();
            if let Some(mut cached) =
                cache.get_fresh_details_if_cached(repo, number, inbox_updated_at)
                && cached.author != "unknown"
                && !cached.author.trim().is_empty()
                && (!cached.diff.is_empty()
                    || cached.changed_files_count == 0
                    || cached.diff_error.is_some())
            {
                cached.body =
                    rewrite_github_asset_urls(&cached.body, repo, &cached.head_ref_name);
                let saved_review = load_saved_review_for_pr(&cached);
                self.pr_loading = false;
                self.diff_loading = false;
                self.apply_loaded_pr(cached, saved_review);
                self.cache_stats = load_cache_stats();
                return;
            }

            if let Some(mut cached) = cache.get_details(repo, number) {
                cached.body =
                    rewrite_github_asset_urls(&cached.body, repo, &cached.head_ref_name);
                stale_has_diff = !cached.diff.is_empty()
                    || cached.changed_files_count == 0
                    || cached.diff_error.is_some();
                stale_details_for_refresh = Some(cached);
            }
        }

        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.pr_load_cancel = Some(cancel_flag.clone());

        if let Some(stale) = stale_details_for_refresh {
            let saved_review = load_saved_review_for_pr(&stale);
            self.pr_loading = true;
            self.diff_loading = !stale_has_diff;
            self.apply_loaded_pr(stale, saved_review);

            let repo_owned = repo.to_string();
            self.spawn_bg(move |tx, waker| {
                let result = get_pull_request_details_cancellable(
                    &repo_owned,
                    number,
                    Some(&cancel_flag),
                );
                if cancel_flag.load(Ordering::Relaxed) {
                    return;
                }

                match result {
                    Ok(mut details) => {
                        let cache = PullRequestCache::default();
                        let reused_diff = if details.changed_files_count == 0 {
                            Some(String::new())
                        } else if !details.head_sha.is_empty() {
                            cache.get_diff(&repo_owned, number, &details.head_sha)
                        } else {
                            None
                        };

                        let saved_review = load_saved_review_for_pr(&details);
                        if let Some(cached_diff) = reused_diff {
                            details.diff = cached_diff;
                            let _ = tx.send(BackgroundMsg::PrDetailsLoaded {
                                repo: repo_owned.clone(),
                                number,
                                result: Ok(details.clone()),
                                saved_review,
                                expect_diff: false,
                            });
                            if let Some(w) = &waker {
                                w();
                            }
                            let _ = cache.save_details(&details);
                            return;
                        }

                        let _ = tx.send(BackgroundMsg::PrDetailsLoaded {
                            repo: repo_owned.clone(),
                            number,
                            result: Ok(details.clone()),
                            saved_review,
                            expect_diff: true,
                        });
                        if let Some(w) = &waker {
                            w();
                        }

                        let (diff, diff_error) = get_pull_request_diff_with_fallback_cancellable(
                            &repo_owned,
                            number,
                            Some(&cancel_flag),
                        );
                        if cancel_flag.load(Ordering::Relaxed) {
                            return;
                        }
                        let _ = tx.send(BackgroundMsg::PrDiffLoaded {
                            repo: repo_owned,
                            number,
                            diff: diff.clone(),
                            diff_error: diff_error.clone(),
                        });
                        if let Some(w) = &waker {
                            w();
                        }
                        details.diff = diff;
                        details.diff_error = diff_error;
                        let _ = cache.save_details(&details);
                    }
                    Err(err) => {
                        let _ = tx.send(BackgroundMsg::PrDetailsLoaded {
                            repo: repo_owned,
                            number,
                            result: Err(err),
                            saved_review: None,
                            expect_diff: false,
                        });
                        if let Some(w) = &waker {
                            w();
                        }
                    }
                }
            });
            return;
        }

        let switching_pr = self.active_pr.as_ref().map(|p| p.pr_key()) != Some(key);
        if switching_pr {
            self.active_pr = None;
            self.active_review = None;
            let current_mode = self.diff.mode();
            let current_wrap = self.diff.wrap();
            self.diff = DiffState::new(Vec::new());
            self.diff.set_mode(current_mode);
            self.diff.set_wrap(current_wrap);
            self.active_visible_diff_path = None;
            self.recompute_finding_indices();
            self.rebuild_file_tree();
        }

        self.pr_loading = true;
        self.diff_loading = true;
        let repo_owned = repo.to_string();
        self.spawn_bg(move |tx, waker| {
            let mut details_opt: Option<GitHubPullRequestDetails> = None;
            let mut diff_out: (String, Option<String>) = (String::new(), None);

            std::thread::scope(|scope| {
                let cancel_ref = cancel_flag.as_ref();
                let h_det = scope.spawn(|| {
                    let result = get_pull_request_details_cancellable(
                        &repo_owned,
                        number,
                        Some(cancel_ref),
                    );
                    if cancel_ref.load(Ordering::Relaxed) {
                        return Err("Command cancelled.".to_string());
                    }
                    let saved_review = match &result {
                        Ok(details) => load_saved_review_for_pr(details),
                        Err(_) => None,
                    };
                    let _ = tx.send(BackgroundMsg::PrDetailsLoaded {
                        repo: repo_owned.clone(),
                        number,
                        result: result.clone(),
                        saved_review,
                        expect_diff: true,
                    });
                    if let Some(w) = &waker {
                        w();
                    }
                    result
                });

                let h_diff = scope.spawn(|| {
                    let (diff, diff_error) = get_pull_request_diff_with_fallback_cancellable(
                        &repo_owned,
                        number,
                        Some(cancel_ref),
                    );
                    if cancel_ref.load(Ordering::Relaxed) {
                        return (String::new(), None);
                    }
                    let _ = tx.send(BackgroundMsg::PrDiffLoaded {
                        repo: repo_owned.clone(),
                        number,
                        diff: diff.clone(),
                        diff_error: diff_error.clone(),
                    });
                    if let Some(w) = &waker {
                        w();
                    }
                    (diff, diff_error)
                });

                if let Ok(Ok(details)) = h_det.join() {
                    details_opt = Some(details);
                }
                diff_out = h_diff.join().unwrap_or_default();
            });

            if !cancel_flag.load(Ordering::Relaxed)
                && let Some(mut details) = details_opt
            {
                details.diff = diff_out.0;
                details.diff_error = diff_out.1;
                let _ = PullRequestCache::default().save_details(&details);
            }
        });
    }

    pub fn start_generate_review(&mut self, tx: &mut Tx) {
        let Some(details) = self.active_pr.clone() else {
            return;
        };
        if self.review_generating_key.is_some() {
            return;
        }
        let key = details.pr_key();
        self.review_generation_id += 1;
        let gen_id = self.review_generation_id;
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.review_cancel_flag = Some(cancel_flag.clone());
        self.review_generating_key = Some(key.clone());
        self.review_generation_error = None;
        self.review_transcript.clear();
        self.review_stream_bytes = 0;
        self.activity_drawer_open = true;

        let settings = self.settings.clone();
        let selected_instruction_id = self.selected_instruction_id.clone();
        let prior_review = self
            .cloud_review_for_active_pr()
            .cloned()
            .or_else(|| self.active_review.clone());
        let discarded_findings = self.active_pr_discarded_findings.clone();
        let (toast_title, toast_desc) = match &prior_review {
            Some(prior) if prior.source != Some(ReviewSource::Local) => (
                format!("Starting local review with {}", settings.code_agent.label()),
                format!(
                    "Reviewing {}#{} with pre-review context",
                    details.repo, details.pull_request_number
                ),
            ),
            Some(_) => (
                format!("Re-running review with {}", settings.code_agent.label()),
                format!(
                    "Re-checking {}#{} with previous review context",
                    details.repo, details.pull_request_number
                ),
            ),
            None => (
                format!("Starting AI review with {}", settings.code_agent.label()),
                format!("Analyzing {}#{}", details.repo, details.pull_request_number),
            ),
        };
        self.push_toast(Tone::Info, toast_title, Some(toast_desc), tx);

        self.spawn_bg(move |bg_tx, waker| {
            let progress_tx = bg_tx.clone();
            let progress_waker = waker.clone();
            let progress_key = key.clone();

            let mut details = details;
            let _ = bg_tx.send(BackgroundMsg::ReviewProgress {
                gen_id,
                key: key.clone(),
                entry: TranscriptEntry {
                    kind: TranscriptKind::Status,
                    text: "Checking GitHub for latest commits and comments...".into(),
                },
                raw_len: 0,
            });
            if let Some(w) = &waker {
                w();
            }

            if let Ok(mut fresh) = get_pull_request_details_cancellable(
                &details.repo,
                details.pull_request_number,
                Some(cancel_flag.as_ref()),
            ) {
                if cancel_flag.load(Ordering::Relaxed) {
                    let _ = bg_tx.send(BackgroundMsg::ReviewFinished {
                        gen_id,
                        key,
                        result: Err("Review cancelled.".to_string()),
                    });
                    if let Some(w) = waker {
                        w();
                    }
                    return;
                }
                let head_changed = fresh.head_sha != details.head_sha;
                if head_changed || details.diff.is_empty() {
                    let (diff, diff_error) = get_pull_request_diff_with_fallback_cancellable(
                        &fresh.repo,
                        fresh.pull_request_number,
                        Some(cancel_flag.as_ref()),
                    );
                    if cancel_flag.load(Ordering::Relaxed) {
                        let _ = bg_tx.send(BackgroundMsg::ReviewFinished {
                            gen_id,
                            key,
                            result: Err("Review cancelled.".to_string()),
                        });
                        if let Some(w) = waker {
                            w();
                        }
                        return;
                    }
                    fresh.diff = diff;
                    fresh.diff_error = diff_error;
                } else {
                    fresh.diff = details.diff.clone();
                    fresh.diff_error = details.diff_error.clone();
                }

                let _ = PullRequestCache::default().save_details(&fresh);
                let _ = bg_tx.send(BackgroundMsg::PrDetailsLoaded {
                    repo: fresh.repo.clone(),
                    number: fresh.pull_request_number,
                    result: Ok(fresh.clone()),
                    saved_review: None,
                    expect_diff: false,
                });
                if let Some(w) = &waker {
                    w();
                }
                details = fresh;
            }

            let result = generate_review_streaming_with_context(
                &details,
                &settings,
                selected_instruction_id.as_deref(),
                prior_review.as_ref(),
                &discarded_findings,
                Some(&cancel_flag),
                move |entry, raw| {
                    let _ = progress_tx.send(BackgroundMsg::ReviewProgress {
                        gen_id,
                        key: progress_key.clone(),
                        entry,
                        raw_len: raw.len(),
                    });
                    if let Some(w) = &progress_waker {
                        w();
                    }
                },
            );

            let _ = bg_tx.send(BackgroundMsg::ReviewFinished { gen_id, key, result });
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn cancel_generate_review(&mut self, tx: &mut Tx) {
        if let Some(flag) = self.review_cancel_flag.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if self.review_generating_key.take().is_some() {
            self.review_generation_id += 1;
            self.review_transcript.push(TranscriptEntry {
                kind: TranscriptKind::Status,
                text: "Review generation cancelled by user.".to_string(),
            });
            self.push_toast(Tone::Info, "AI review cancelled", None, tx);
        }
    }

    pub fn trigger_publish_finding(&mut self, finding_id: &str, custom_body: Option<String>) {
        let Some(details) = self.active_pr.clone() else {
            return;
        };
        if self.publishing_finding_ids.iter().any(|id| id == finding_id) {
            return;
        }
        let custom_trimmed = custom_body
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let Some(review) = &mut self.active_review else {
            return;
        };
        let Some(finding_mut) = review.findings.iter_mut().find(|f| f.id == finding_id) else {
            return;
        };
        if let Some(trimmed) = &custom_trimmed {
            finding_mut.suggested_comment_body = Some(trimmed.clone());
        }
        let finding = finding_mut.clone();
        let reviewed_sha = review.reviewed_head_sha.trim().to_string();
        let review_snapshot = review.clone();
        self.publishing_finding_ids.push(finding.id.clone());
        let key = details.pr_key();
        let head_sha = if reviewed_sha.is_empty() {
            details.head_sha.clone()
        } else {
            reviewed_sha.clone()
        };
        let f_id = finding.id.clone();

        self.spawn_bg(move |tx, waker| {
            let result = if !reviewed_sha.is_empty()
                && !details.head_sha.trim().is_empty()
                && reviewed_sha != details.head_sha.trim()
            {
                Err(
                    "This review was generated for an older commit. Regenerate the review for the latest commit before publishing."
                        .to_string(),
                )
            } else {
                let mut publish_details = details;
                if !reviewed_sha.is_empty() {
                    publish_details.head_sha = reviewed_sha;
                }
                publish_finding(&publish_details, &finding, custom_trimmed.as_deref())
            };
            let _ = tx.send(BackgroundMsg::FindingPublished {
                key,
                head_sha,
                finding_id: f_id,
                review_snapshot,
                result,
            });
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn trigger_publish_custom_inline_comment(&mut self) {
        let Some(InlineComposerTarget::NewComment { file_idx, range }) =
            self.inline_composer.clone()
        else {
            return;
        };
        let Some(details) = self.active_pr.clone() else {
            return;
        };
        let Some(file_diff) = self.diff.files().get(file_idx) else {
            return;
        };
        let file_path = file_diff.path().to_string();
        let body = self.inline_comment_edit.text.trim().to_string();
        if body.is_empty() {
            return;
        }

        let start_line = range.start.line.min(range.end.line);
        let end_line = range.start.line.max(range.end.line);
        let key = details.pr_key();
        self.inline_submitting = true;

        self.spawn_bg(move |tx, waker| {
            let result = publish_inline_comment(
                &details.repo,
                details.pull_request_number,
                &details.head_sha,
                &file_path,
                Some(start_line),
                Some(end_line),
                &body,
            );
            let _ = tx.send(BackgroundMsg::InlineCommentPublished {
                key,
                file_path,
                line: end_line,
                body,
                result,
            });
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn trigger_submit_review(&mut self, event: ReviewSubmitEvent) {
        let Some(details) = self.active_pr.clone() else {
            return;
        };
        let review_snapshot = self.active_review.clone();
        let findings = review_snapshot
            .as_ref()
            .map(|r| r.findings.clone())
            .unwrap_or_default();
        let body_text = match event {
            ReviewSubmitEvent::Approve => String::new(),
            ReviewSubmitEvent::RequestChanges => self.review_body_edit.text.trim().to_string(),
        };
        let key = details.pr_key();
        let head_sha = review_snapshot
            .as_ref()
            .map(|r| r.reviewed_head_sha.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| details.head_sha.clone());
        self.submitting_review = true;
        self.modal = ActiveModal::None;

        self.spawn_bg(move |tx, waker| {
            let body_opt = if body_text.is_empty() {
                None
            } else {
                Some(body_text.as_str())
            };
            let result = submit_review(&details, event, body_opt, &findings);
            let _ = tx.send(BackgroundMsg::ReviewSubmitted {
                key,
                head_sha,
                event,
                review_snapshot,
                result,
            });
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn trigger_export_review(&mut self) {
        let Some(details) = self.active_pr.clone() else {
            return;
        };
        let Some(review) = self.active_review.clone() else {
            return;
        };
        let export_dir = self.settings.review_export_directory.clone();
        self.spawn_bg(move |tx, waker| {
            let res = export_review_to_file(&details, &review, export_dir.as_deref());
            let _ = tx.send(BackgroundMsg::ReviewExported(res));
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn drain_background(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.bg_rx.try_recv() {
            match msg {
                BackgroundMsg::StartupMetaLoaded {
                    agents,
                    cache_stats,
                } => {
                    self.agents = agents;
                    self.cache_stats = cache_stats;
                    changed = true;
                }
                BackgroundMsg::AuthChecked(auth) => {
                    self.auth_loading = false;
                    let became_authed = auth.authenticated && !self.auth.authenticated;
                    self.auth = auth;
                    if became_authed {
                        self.login_output.clear();
                        if self.inbox_prs.is_empty() && !self.inbox_loading {
                            self.refresh_inbox();
                        }
                    }
                    changed = true;
                }
                BackgroundMsg::AuthLoginLine(line) => {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        self.login_output.push(trimmed.to_string());
                        if self.login_output.len() > 30 {
                            self.login_output.remove(0);
                        }
                        changed = true;
                    }
                }
                BackgroundMsg::AgentStatusRefreshed { agents, models } => {
                    self.agents = agents;
                    self.models = models.models;
                    self.models_warning = models.warning;
                    self.models_loading = false;
                    changed = true;
                }
                BackgroundMsg::ModelsLoaded { agent, result } => {
                    if self.settings.code_agent == agent {
                        self.models = result.models;
                        self.models_warning = result.warning;
                        self.models_loading = false;
                        changed = true;
                    }
                }
                BackgroundMsg::PeriodicInboxTick => {
                    self.periodic_tick_pending.store(false, Ordering::Relaxed);
                    if self.screen == Screen::Workspace
                        && !self.inbox_loading
                        && !self.inbox_fetch_in_flight
                    {
                        self.spawn_inbox_fetch(true);
                    }
                }
                BackgroundMsg::InboxLoaded { result, quiet } => {
                    self.inbox_fetch_in_flight = false;
                    if !quiet {
                        self.inbox_loading = false;
                        changed = true;
                    }
                    match result {
                        Ok(list) => {
                            if !quiet || self.inbox_prs != list {
                                changed = true;
                                self.apply_inbox_list(list);
                            }
                        }
                        Err(err) => {
                            if !quiet {
                                self.inbox_error = Some(err.clone());
                                self.log_error("Refresh inbox", &err);
                                self.push_toast(
                                    Tone::Error,
                                    "Failed to load PR inbox",
                                    Some(err),
                                    tx,
                                );
                            }
                        }
                    }
                }
                BackgroundMsg::SearchCompleted { query, result } => {
                    self.search_loading = false;
                    changed = true;
                    match result {
                        Ok(list) => {
                            self.search_results = Some(list);
                        }
                        Err(err) => {
                            self.log_error(format!("Search `{query}`"), &err);
                            self.push_toast(Tone::Error, "PR search failed", Some(err), tx);
                        }
                    }
                }
                BackgroundMsg::PrDetailsLoaded {
                    repo,
                    number,
                    result,
                    saved_review,
                    expect_diff,
                } => {
                    let key = format!("{repo}#{number}");
                    if self.selected_pr_key.as_deref() != Some(&key) {
                        continue;
                    }
                    self.pr_loading = false;
                    changed = true;
                    match result {
                        Ok(mut details) => {
                            self.pr_error = None;
                            if let Some((p_key, p_diff, p_err)) = self.pending_diff.take()
                                && p_key == key
                            {
                                details.diff = p_diff;
                                details.diff_error = p_err;
                                self.diff_loading = false;
                            } else if details.diff.is_empty()
                                && let Some(existing) = self.active_pr.as_ref().filter(|p| {
                                    p.pr_key() == key
                                        && p.head_sha == details.head_sha
                                        && (!p.diff.is_empty()
                                            || p.diff_error.is_some()
                                            || !self.diff_loading)
                                })
                            {
                                // `PrDiffLoaded` already arrived while `active_pr` was populated
                                // (e.g. from cache or a fast remote server bundle) before `gh`
                                // details finished. Preserve the loaded diff instead of resetting
                                // `diff_loading` back to `true` forever.
                                details.diff = existing.diff.clone();
                                details.diff_error = existing.diff_error.clone();
                                self.diff_loading = false;
                            } else {
                                self.diff_loading = expect_diff
                                    && details.diff.is_empty()
                                    && details.changed_files_count != 0;
                            }
                            let saved_review = self.prefer_current_review(&details, saved_review);
                            self.apply_loaded_pr(details, saved_review);
                            self.cache_stats = load_cache_stats();
                        }
                        Err(err) if self
                            .active_pr
                            .as_ref()
                            .is_some_and(|p| p.pr_key() == key) =>
                        {
                            // Details already shown (cached or from the remote
                            // server); keep them and only record the gh failure.
                            self.diff_loading = false;
                            self.log_error(format!("Load {key}"), &err);
                        }
                        Err(err) => {
                            self.diff_loading = false;
                            self.pr_error = Some(err.clone());
                            self.log_error(format!("Load {key}"), &err);
                            self.push_toast(
                                Tone::Error,
                                format!("Failed to load {key}"),
                                Some(err),
                                tx,
                            );
                        }
                    }
                }
                BackgroundMsg::PrDiffLoaded {
                    repo,
                    number,
                    diff,
                    diff_error,
                } => {
                    let key = format!("{repo}#{number}");
                    if self.selected_pr_key.as_deref() != Some(&key) {
                        continue;
                    }
                    self.diff_loading = false;
                    changed = true;
                    let matching_active = self
                        .active_pr
                        .as_ref()
                        .is_some_and(|p| p.pr_key() == key);
                    if matching_active {
                        let parsed_files = if diff.is_empty() {
                            Vec::new()
                        } else if let Some(head_key) = self.active_pr.as_ref().map(|p| p.head_key())
                            && let Some(cached) = self.parsed_diff_cache.get(&head_key)
                        {
                            cached.clone()
                        } else {
                            diff::parse(&diff)
                        };
                        if let Some(pr) = &mut self.active_pr {
                            let head_key = pr.head_key();
                            pr.diff = diff;
                            pr.diff_error = diff_error;
                            self.cache_parsed_diff(head_key, parsed_files.clone());
                        }
                        let current_mode = self.diff.mode();
                        let current_wrap = self.diff.wrap();
                        let mut new_diff = DiffState::new(parsed_files);
                        new_diff.set_mode(current_mode);
                        new_diff.set_wrap(current_wrap);
                        self.diff = new_diff;
                        self.active_visible_diff_path = None;
                        self.recompute_finding_indices();
                        self.rebuild_file_tree();
                        self.rebuild_diff_annotations();
                        if self.pending_diff_jump.is_some()
                            && self.active_tab == WorkspaceTab::Changes
                        {
                            tx.wake_after(std::time::Duration::from_millis(16));
                        }
                        self.cache_stats = load_cache_stats();
                    } else {
                        self.pending_diff = Some((key, diff, diff_error));
                    }
                }
                BackgroundMsg::ReviewProgress {
                    gen_id,
                    key,
                    entry,
                    raw_len,
                } => {
                    if self.review_generation_id == gen_id
                        && self.review_generating_key.as_deref() == Some(&key)
                    {
                        self.review_transcript.push(entry);
                        if self.review_transcript.len() > 500 {
                            let excess = self.review_transcript.len() - 500;
                            self.review_transcript.drain(..excess);
                        }
                        self.review_stream_bytes = raw_len;
                        changed = true;
                    }
                }
                BackgroundMsg::ReviewFinished {
                    gen_id,
                    key,
                    result,
                } => {
                    if self.review_generation_id != gen_id {
                        continue;
                    }
                    if self.review_generating_key.as_deref() == Some(&key) {
                        self.review_generating_key = None;
                    }
                    self.review_cancel_flag = None;
                    changed = true;
                    let is_current_pr = self
                        .active_pr
                        .as_ref()
                        .map(|p| p.pr_key() == key)
                        .unwrap_or_else(|| self.selected_pr_key.as_deref() == Some(&key));
                    match result {
                        Ok(mut review) => {
                            review.source = Some(ReviewSource::Local);
                            self.local_reviewed_pr_keys.insert(normalized_pr_key(&key));
                            if is_current_pr {
                                filter_discarded_findings(
                                    &mut review,
                                    &self.active_pr_discarded_findings,
                                );
                            }
                            self.review_generation_error = None;
                            self.activity_drawer_open = false;
                            let findings_len = review.findings.len();
                            if is_current_pr {
                                self.set_active_review(Some(review));
                            }
                            self.cache_stats = load_cache_stats();
                            self.push_toast(
                                Tone::Success,
                                "AI review ready",
                                Some(format!("Identified {findings_len} finding(s) on {key}.")),
                                tx,
                            );
                        }
                        Err(err) => {
                            if is_current_pr {
                                self.review_generation_error = Some(err.clone());
                            }
                            self.log_error(format!("Generate review for {key}"), &err);
                            self.push_toast(
                                Tone::Error,
                                "AI review generation failed",
                                Some(err),
                                tx,
                            );
                        }
                    }
                }
                BackgroundMsg::FindingPublished {
                    key,
                    head_sha,
                    finding_id,
                    mut review_snapshot,
                    result,
                } => {
                    self.publishing_finding_ids.retain(|id| id != &finding_id);
                    changed = true;
                    match result {
                        Ok(pub_state) => {
                            if let Some(f) =
                                review_snapshot.findings.iter_mut().find(|f| f.id == finding_id)
                            {
                                f.publication = Some(pub_state.clone());
                            }
                            if !self.is_headless_scene
                                && let Some((repo, number)) = split_pr_key(&key)
                                && !head_sha.is_empty()
                            {
                                let _ = ReviewStore::default().save_generated_review(
                                    &repo,
                                    number,
                                    &head_sha,
                                    &review_snapshot,
                                );
                            }
                            let is_active = self
                                .active_pr
                                .as_ref()
                                .is_some_and(|p| p.pr_key() == key);
                            if is_active {
                                if let Some(review) = &mut self.active_review
                                    && let Some(f) =
                                        review.findings.iter_mut().find(|f| f.id == finding_id)
                                {
                                    f.publication = Some(pub_state);
                                }
                                if matches!(
                                    &self.inline_composer,
                                    Some(InlineComposerTarget::EditFinding { finding_id: id }) if id == &finding_id
                                ) {
                                    self.inline_composer = None;
                                }
                                if matches!(
                                    &self.review_finding_edit,
                                    Some((id, _)) if id == &finding_id
                                ) {
                                    self.review_finding_edit = None;
                                }
                                self.recompute_finding_indices();
                                self.rebuild_diff_annotations();
                            }
                            self.push_toast(
                                Tone::Success,
                                "Inline comment published",
                                Some(format!("Posted comment to {key} on GitHub.")),
                                tx,
                            );
                        }
                        Err(err) => {
                            self.log_error("Publish inline finding", &err);
                            self.push_toast(
                                Tone::Error,
                                "Failed to publish comment",
                                Some(err),
                                tx,
                            );
                        }
                    }
                }
                BackgroundMsg::InlineCommentPublished {
                    key,
                    file_path,
                    line,
                    body,
                    result,
                } => {
                    self.inline_submitting = false;
                    changed = true;
                    match result {
                        Ok(comment_url) => {
                            if let Some(details) = &mut self.active_pr
                                && details.pr_key() == key
                            {
                                details.review_threads.push(GitHubPullRequestReviewThread {
                                    id: format!("local-thread-{}", details.review_threads.len() + 1),
                                    path: Some(file_path),
                                    line: Some(line),
                                    is_resolved: false,
                                    is_outdated: false,
                                    comments: vec![GitHubThreadComment {
                                        author: self
                                            .auth
                                            .username
                                            .clone()
                                            .unwrap_or_else(|| "you".into()),
                                        body,
                                        created_at: Some(now_iso_timestamp()),
                                        url: comment_url,
                                    }],
                                });
                            }
                            self.inline_composer = None;
                            self.inline_comment_edit = TextEdit::new("");
                            self.diff.set_selection(None);
                            self.rebuild_diff_annotations();
                            self.push_toast(
                                Tone::Success,
                                "Inline comment posted",
                                None,
                                tx,
                            );
                        }
                        Err(err) => {
                            self.log_error("Post inline comment", &err);
                            self.push_toast(
                                Tone::Error,
                                "Failed to post inline comment",
                                Some(err),
                                tx,
                            );
                        }
                    }
                }
                BackgroundMsg::ReviewSubmitted {
                    key,
                    head_sha,
                    event,
                    mut review_snapshot,
                    result,
                } => {
                    self.submitting_review = false;
                    changed = true;
                    match result {
                        Ok(outcome) => {
                            if let Some(snapshot) = &mut review_snapshot {
                                for (f_id, pub_info) in &outcome.newly_published {
                                    if let Some(f) =
                                        snapshot.findings.iter_mut().find(|f| f.id == *f_id)
                                    {
                                        f.publication = Some(pub_info.clone());
                                    }
                                }
                                if let Some(refreshed) = &outcome.refreshed_details {
                                    snapshot.findings = reconcile_published_findings(
                                        &snapshot.findings,
                                        &refreshed.review_threads,
                                    );
                                }
                                if !self.is_headless_scene
                                    && let Some((repo, number)) = split_pr_key(&key)
                                    && !head_sha.is_empty()
                                {
                                    let _ = ReviewStore::default().save_generated_review(
                                        &repo,
                                        number,
                                        &head_sha,
                                        snapshot,
                                    );
                                }
                            }
                            let is_active = self
                                .active_pr
                                .as_ref()
                                .is_some_and(|p| p.pr_key() == key);
                            if is_active {
                                if let Some(review) = &mut self.active_review {
                                    for (f_id, pub_info) in outcome.newly_published {
                                        if let Some(f) =
                                            review.findings.iter_mut().find(|f| f.id == f_id)
                                        {
                                            f.publication = Some(pub_info);
                                        }
                                    }
                                }
                                if let Some(mut refreshed) = outcome.refreshed_details {
                                    if let Some(review) = &mut self.active_review {
                                        review.findings = reconcile_published_findings(
                                            &review.findings,
                                            &refreshed.review_threads,
                                        );
                                    }
                                    let current_review = self.active_review.clone();
                                    if refreshed.pr_key() == key {
                                        if refreshed.diff.is_empty()
                                            && let Some(prev) = &self.active_pr
                                        {
                                            refreshed.diff = prev.diff.clone();
                                        }
                                        self.apply_loaded_pr(refreshed, current_review);
                                    }
                                }
                                self.recompute_finding_indices();
                                self.rebuild_diff_annotations();
                            }
                            self.push_toast(
                                Tone::Success,
                                format!("Submitted `{}` review", event.label()),
                                Some(format!("Published to {key} on GitHub.")),
                                tx,
                            );
                        }
                        Err(err) => {
                            self.log_error("Submit review", &err);
                            self.push_toast(
                                Tone::Error,
                                "Failed to submit review",
                                Some(err),
                                tx,
                            );
                        }
                    }
                }
                BackgroundMsg::ImageLoaded { url, result } => {
                    self.loading_image_urls.remove(&url);
                    if let Ok(bytes) = result
                        && let Some(cache) = &self.image_cache
                    {
                        let img = cache.load(bytes);
                        let imgs = Arc::make_mut(&mut self.loaded_images);
                        if imgs.len() >= 64 {
                            imgs.clear();
                        }
                        imgs.insert(url, img);
                        changed = true;
                    }
                }
                BackgroundMsg::ReviewExported(res) => {
                    changed = true;
                    match res {
                        Ok(path) => {
                            self.push_toast(
                                Tone::Success,
                                "Review exported to Markdown",
                                Some(path.display().to_string()),
                                tx,
                            );
                        }
                        Err(err) => {
                            self.log_error("Export review", &err);
                            self.push_toast(Tone::Error, "Export failed", Some(err), tx);
                        }
                    }
                }
                BackgroundMsg::CacheCleared(res) => {
                    changed = true;
                    match res {
                        Ok(stats) => {
                            self.cache_stats = stats;
                            self.push_toast(
                                Tone::Success,
                                "Local cache cleared",
                                Some("Removed cached PR diffs and stored reviews.".into()),
                                tx,
                            );
                        }
                        Err(err) => {
                            self.log_error("Clear cache", &err);
                            self.push_toast(Tone::Error, "Failed to clear cache", Some(err), tx);
                        }
                    }
                }
                remote_msg => {
                    changed |= self.handle_remote_msg(remote_msg, tx);
                }
            }
        }
        changed
    }

    fn cache_parsed_diff(&mut self, head_key: String, parsed: Vec<FileDiff>) {
        self.parsed_diff_order.retain(|k| k != &head_key);
        if self.parsed_diff_order.len() >= 16
            && let Some(oldest) = self.parsed_diff_order.pop_front()
        {
            self.parsed_diff_cache.remove(&oldest);
        }
        self.parsed_diff_order.push_back(head_key.clone());
        self.parsed_diff_cache.insert(head_key, parsed);
    }

    pub fn apply_loaded_pr(
        &mut self,
        mut details: GitHubPullRequestDetails,
        mut saved_review: Option<GeneratedReview>,
    ) {
        if (details.author == "unknown" || details.author.trim().is_empty())
            && let Some(summary) = &self.selected_pr_summary
            && summary.repo == details.repo
            && summary.number == details.pull_request_number
            && !summary.author.trim().is_empty()
        {
            details.author = summary.author.clone();
        }
        self.request_pr_images(&details.body);

        let same_pr = self
            .active_pr
            .as_ref()
            .is_some_and(|prev| prev.pr_key() == details.pr_key());
        if !same_pr {
            self.pending_diff_jump = None;
            self.active_pr_discarded_findings.clear();
        }
        if !self.is_headless_scene {
            let stored = DiscardedFindingsStore::default()
                .get_for_pr(&details.repo, details.pull_request_number);
            merge_discarded_findings(&mut self.active_pr_discarded_findings, stored);
        }
        if let Some(ref mut rev) = saved_review {
            filter_discarded_findings(rev, &self.active_pr_discarded_findings);
        }
        let reuse_existing_diff = self.active_pr.as_ref().is_some_and(|prev| {
            prev.pr_key() == details.pr_key()
                && prev.head_sha == details.head_sha
                && prev.diff == details.diff
                && !self.diff.files().is_empty()
        });

        if !reuse_existing_diff {
            let parsed_files = if !details.diff.is_empty() {
                let head_key = details.head_key();
                if let Some(cached) = self.parsed_diff_cache.get(&head_key) {
                    cached.clone()
                } else {
                    let parsed = diff::parse(&details.diff);
                    self.cache_parsed_diff(head_key, parsed.clone());
                    parsed
                }
            } else {
                Vec::new()
            };

            let current_mode = self.diff.mode();
            let current_wrap = self.diff.wrap();

            let mut new_diff = DiffState::new(parsed_files);
            new_diff.set_mode(current_mode);
            new_diff.set_wrap(current_wrap);
            self.diff = new_diff;
            self.active_visible_diff_path = None;
        }

        self.active_pr = Some(details);
        self.set_active_review(saved_review);
    }

    pub fn set_active_review(&mut self, review: Option<GeneratedReview>) {
        self.review_body_edit = TextEdit::new("");
        self.review_finding_edit = None;
        if review
            .as_ref()
            .is_some_and(|r| r.source == Some(ReviewSource::Local))
            && let Some(pr) = &self.active_pr
        {
            self.local_reviewed_pr_keys
                .insert(normalized_pr_key(&pr.pr_key()));
        }
        self.active_review = review;
        self.recompute_finding_indices();
        self.rebuild_file_tree();
        self.rebuild_diff_annotations();
    }

    pub fn recompute_finding_indices(&mut self) {
        self.finding_idx_by_id.clear();
        let Some(review) = &self.active_review else {
            self.pr_file_finding_counts.clear();
            self.diff_file_finding_counts.clear();
            return;
        };

        self.finding_idx_by_id.reserve(review.findings.len());
        for (idx, f) in review.findings.iter().enumerate() {
            self.finding_idx_by_id.insert(f.id.clone(), idx);
        }

        self.pr_file_finding_counts = if let Some(pr) = &self.active_pr {
            pr.files
                .iter()
                .map(|f| {
                    review
                        .findings
                        .iter()
                        .filter(|finding| paths_match(&finding.file_path, &f.path))
                        .count()
                })
                .collect()
        } else {
            Vec::new()
        };

        let diff_files = self.diff.files();
        self.diff_file_finding_counts = diff_files
            .iter()
            .map(|f| {
                let p = f.path();
                review
                    .findings
                    .iter()
                    .filter(|finding| paths_match(&finding.file_path, p))
                    .count()
            })
            .collect();
    }

    pub fn request_pr_images(&mut self, markdown: &str) {
        if self.image_cache.is_none() || self.is_headless_scene {
            return;
        }
        for url in extract_markdown_image_urls(markdown).into_iter().take(16) {
            if self.loaded_images.contains_key(&url)
                || !self.loading_image_urls.insert(url.clone())
            {
                continue;
            }
            self.spawn_bg(move |tx, waker| {
                let result = fetch_github_asset_bytes(&url);
                let _ = tx.send(BackgroundMsg::ImageLoaded { url, result });
                if let Some(w) = waker {
                    w();
                }
            });
        }
    }

    pub fn save_active_review_for_key(&self, pr_key: &str) {
        if self.is_headless_scene {
            return;
        }
        let Some(review) = &self.active_review else {
            return;
        };
        let Some((repo, num_str)) = pr_key.rsplit_once('#') else {
            return;
        };
        let Ok(number) = num_str.parse::<u64>() else {
            return;
        };
        let head_sha = if !review.reviewed_head_sha.is_empty() {
            review.reviewed_head_sha.as_str()
        } else if let Some(pr) = &self.active_pr {
            pr.head_sha.as_str()
        } else {
            ""
        };
        let _ = ReviewStore::default().save_generated_review(repo, number, head_sha, review);
    }

    pub fn discard_finding_by_id(&mut self, finding_id: &str) -> bool {
        let Some(review) = &mut self.active_review else {
            return false;
        };
        let Some(pos) = review.findings.iter().position(|f| f.id == finding_id) else {
            return false;
        };
        let removed = review.findings.remove(pos);
        let discarded = discarded_from_finding(&removed, now_iso_timestamp());
        merge_discarded_findings(
            &mut self.active_pr_discarded_findings,
            vec![discarded.clone()],
        );
        if let Some(ref mut remote_rev) = self.active_pr_remote_review {
            filter_discarded_findings(remote_rev, std::slice::from_ref(&discarded));
        }
        if matches!(
            &self.inline_composer,
            Some(InlineComposerTarget::EditFinding { finding_id: id }) if id == finding_id
        ) {
            self.inline_composer = None;
        }
        if matches!(
            &self.review_finding_edit,
            Some((id, _)) if id == finding_id
        ) {
            self.review_finding_edit = None;
        }
        if let Some((repo, number, key)) = self
            .active_pr
            .as_ref()
            .map(|pr| (pr.repo.clone(), pr.pull_request_number, pr.pr_key()))
        {
            self.save_active_review_for_key(&key);
            if !self.is_headless_scene {
                let _ = DiscardedFindingsStore::default().add_for_pr(
                    &repo,
                    number,
                    discarded.clone(),
                );
                if let Some(client) = self.remote_client() {
                    self.spawn_bg(move |_, _| {
                        let _ = client.record_discarded_finding(&repo, number, &discarded);
                    });
                }
            }
        }
        self.recompute_finding_indices();
        self.rebuild_file_tree();
        self.rebuild_diff_annotations();
        true
    }

    pub fn discard_finding(&mut self, finding_id: &str, tx: &mut Tx) {
        if self.discard_finding_by_id(finding_id) {
            self.push_toast(Tone::Info, "Finding discarded", None, tx);
        }
    }

    pub fn save_finding_comment_by_id(
        &mut self,
        finding_id: &str,
        body: String,
    ) -> Result<(), &'static str> {
        let trimmed = body.trim().to_string();
        if trimmed.is_empty() {
            return Err("Comment body cannot be empty");
        }
        let Some(review) = &mut self.active_review else {
            return Err("No active review");
        };
        let Some(finding) = review.findings.iter_mut().find(|f| f.id == finding_id) else {
            return Err("Finding not found");
        };
        finding.suggested_comment_body = Some(trimmed);
        if matches!(
            &self.inline_composer,
            Some(InlineComposerTarget::EditFinding { finding_id: id }) if id == finding_id
        ) {
            self.inline_composer = None;
        }
        if matches!(
            &self.review_finding_edit,
            Some((id, _)) if id == finding_id
        ) {
            self.review_finding_edit = None;
        }
        if let Some(key) = self.active_pr.as_ref().map(|pr| pr.pr_key()) {
            self.save_active_review_for_key(&key);
        }
        Ok(())
    }

    pub fn save_finding_comment(&mut self, finding_id: &str, body: String, tx: &mut Tx) {
        match self.save_finding_comment_by_id(finding_id, body) {
            Ok(()) => self.push_toast(Tone::Success, "Draft comment saved", None, tx),
            Err(err) => self.push_toast(Tone::Warning, "Cannot save comment", Some(err.into()), tx),
        }
    }

    pub fn active_instruction_content(&self) -> String {
        let picked = self
            .selected_instruction_id
            .as_deref()
            .and_then(|id| self.settings.custom_instructions.iter().find(|i| i.id == id))
            .or_else(|| self.settings.custom_instructions.first());
        picked
            .map(|i| i.content.trim().to_string())
            .unwrap_or_default()
    }

    pub fn select_instruction(&mut self, id: String) {
        let changed = self.selected_instruction_id.as_deref() != Some(id.as_str());
        if self.settings.custom_instructions.iter().any(|i| i.id == id) {
            self.selected_instruction_id = Some(id);
            if changed {
                self.sync_remote_preferences();
            }
        }
        self.instruction_select_open = false;
    }

    pub fn sync_selected_instruction(&mut self) {
        let valid = self
            .selected_instruction_id
            .as_deref()
            .is_some_and(|id| self.settings.custom_instructions.iter().any(|i| i.id == id));
        if !valid {
            self.selected_instruction_id =
                self.settings.custom_instructions.first().map(|i| i.id.clone());
        }
    }

    pub fn is_settings_dirty(&self) -> bool {
        let edited = self.settings_export_dir_edit.text.trim();
        let saved = self
            .settings
            .review_export_directory
            .as_deref()
            .unwrap_or("")
            .trim();
        edited != saved
    }

    pub fn discard_settings_edits(&mut self) {
        let saved = self
            .settings
            .review_export_directory
            .clone()
            .unwrap_or_default();
        self.settings_export_dir_edit = TextEdit::new(saved);
    }

    pub fn rebuild_file_tree(&mut self) {
        let diff_files = self.diff.files();
        let entries: Vec<(String, FileMeta)> = if !diff_files.is_empty() {
            diff_files
                .iter()
                .enumerate()
                .map(|(idx, f)| {
                    let path = f.path().to_string();
                    let (additions, deletions) = (f.additions() as u32, f.deletions() as u32);
                    let findings_count = self
                        .diff_file_finding_counts
                        .get(idx)
                        .copied()
                        .unwrap_or(0);
                    (
                        path.clone(),
                        FileMeta {
                            path,
                            file_idx: idx,
                            additions,
                            deletions,
                            findings_count,
                        },
                    )
                })
                .collect()
        } else if let Some(pr) = &self.active_pr {
            pr.files
                .iter()
                .enumerate()
                .map(|(idx, f)| {
                    let path = f.path.clone();
                    let findings_count = self
                        .pr_file_finding_counts
                        .get(idx)
                        .copied()
                        .unwrap_or(0);
                    (
                        path.clone(),
                        FileMeta {
                            path,
                            file_idx: idx,
                            additions: f.additions,
                            deletions: f.deletions,
                            findings_count,
                        },
                    )
                })
                .collect()
        } else {
            Vec::new()
        };

        self.file_tree =
            FileTree::new().build(entries.iter().map(|(p, m)| (p.as_str(), m.clone())));
        self.file_tree.expand_all();
    }

    pub fn rebuild_diff_annotations(&mut self) {
        let mut annotations = Vec::new();
        let files = self.diff.files();

        // 1. Existing GitHub review threads
        if let Some(details) = &self.active_pr {
            for (t_idx, thread) in details.review_threads.iter().enumerate() {
                if thread.comments.is_empty() {
                    continue;
                }
                let Some(path) = thread.path.as_deref() else {
                    continue;
                };
                let Some(file_idx) = find_file_index(files, path) else {
                    continue;
                };
                let target_line = thread.line.unwrap_or(1);
                if let Some(line_ref) = resolve_diff_line(&files[file_idx], target_line) {
                    annotations.push(Annotation::new(
                        file_idx,
                        line_ref,
                        format!("thread:{t_idx}"),
                    ));
                }
            }
        }

        // 2. AI Review findings
        if let Some(review) = &self.active_review {
            for finding in &review.findings {
                if finding.file_path.trim().is_empty() {
                    continue;
                }
                let Some(file_idx) = find_file_index(files, &finding.file_path) else {
                    continue;
                };
                let target_line = finding.target_line().unwrap_or(1);
                if let Some(line_ref) = resolve_diff_line(&files[file_idx], target_line) {
                    annotations.push(Annotation::new(
                        file_idx,
                        line_ref,
                        format!("finding:{}", finding.id),
                    ));
                }
            }
        }

        // 3. Active inline comment composer
        if let Some(InlineComposerTarget::NewComment { file_idx, range }) = &self.inline_composer
            && *file_idx < files.len()
        {
            annotations.push(Annotation::new(*file_idx, range.end, "composer"));
        }

        self.diff.set_annotations(annotations);
    }

    pub fn toggle_repo_section(&mut self, repo: &str) {
        if !self.collapsed_repo_sections.remove(repo) {
            self.collapsed_repo_sections.insert(repo.to_string());
        }
    }

    pub fn clear_inbox_filters(&mut self) {
        self.search_results = None;
        self.search_edit = TextEdit::new("");
        self.selected_repo_filter = None;
        self.selected_author_filter = None;
        self.selected_reviewer_filter = None;
    }

    pub fn has_active_inbox_filter(&self) -> bool {
        self.search_results.is_some()
            || !self.search_edit.text.trim().is_empty()
            || self.selected_repo_filter.is_some()
            || self.selected_author_filter.is_some()
            || self.selected_reviewer_filter.is_some()
    }

    pub fn matches_search_query(
        pr: &GitHubPullRequestSummary,
        query: &str,
        mode: SearchMode,
    ) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        let num_str = pr.number.to_string();
        match mode {
            SearchMode::Smart => {
                let q_handle = q.strip_prefix('@').unwrap_or(&q);
                pr.repo.to_ascii_lowercase().contains(&q)
                    || pr.title.to_ascii_lowercase().contains(&q)
                    || pr.author.to_ascii_lowercase().contains(q_handle)
                    || pr.url.to_ascii_lowercase().contains(&q)
                    || num_str.contains(&q)
                    || format!("{}#{}", pr.repo, pr.number)
                        .to_ascii_lowercase()
                        .contains(&q)
                    || pr
                        .requested_reviewers
                        .iter()
                        .any(|r| r.to_ascii_lowercase().contains(q_handle))
            }
            SearchMode::Repo => pr.repo.to_ascii_lowercase().contains(&q),
            SearchMode::Author => {
                let q_author = q.trim_start_matches('@');
                pr.author.to_ascii_lowercase().contains(q_author)
            }
            SearchMode::Title => pr.title.to_ascii_lowercase().contains(&q),
            SearchMode::ReviewRequested => {
                let q_rev = q.trim_start_matches('@');
                if !pr.requested_reviewers.is_empty() {
                    pr.requested_reviewers
                        .iter()
                        .any(|r| r.to_ascii_lowercase().contains(q_rev))
                } else {
                    let kind = match pr.review_request_type {
                        ReviewRequestType::Direct => "direct",
                        ReviewRequestType::Team => "team",
                    };
                    kind.contains(q_rev)
                }
            }
        }
    }

    /// Returns `(query_matched_prs, direct_count, team_count, fully_filtered_prs)`.
    /// `query_matched_prs` excludes the repo/author/reviewer chip selection so the chip
    /// strip keeps showing all available choices even while a chip is selected.
    pub fn filtered_prs_with_counts(
        &self,
    ) -> (
        Vec<&GitHubPullRequestSummary>,
        usize,
        usize,
        Vec<&GitHubPullRequestSummary>,
    ) {
        let trimmed_query = self.search_edit.text.trim();
        let using_remote_results = !trimmed_query.is_empty() && self.search_results.is_some();
        let source = if using_remote_results {
            self.search_results.as_deref().unwrap_or(&self.inbox_prs)
        } else {
            &self.inbox_prs
        };

        let mut query_matched = Vec::with_capacity(source.len());
        let mut chip_matched = Vec::with_capacity(source.len());
        let mut direct_count = 0usize;
        let mut team_count = 0usize;

        for pr in source {
            if !using_remote_results && !Self::matches_search_query(pr, trimmed_query, self.search_mode)
            {
                continue;
            }
            query_matched.push(pr);

            if let Some(repo) = &self.selected_repo_filter
                && &pr.repo != repo
            {
                continue;
            }
            if let Some(author) = &self.selected_author_filter
                && !pr.author.eq_ignore_ascii_case(author)
            {
                continue;
            }
            if let Some(reviewer) = &self.selected_reviewer_filter
                && !pr
                    .requested_reviewers
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(reviewer))
            {
                continue;
            }

            match pr.review_request_type {
                ReviewRequestType::Direct => direct_count += 1,
                ReviewRequestType::Team => team_count += 1,
            }

            let matches_inbox_type = match self.inbox_filter {
                InboxFilter::All => true,
                InboxFilter::Direct => pr.review_request_type == ReviewRequestType::Direct,
                InboxFilter::Team => pr.review_request_type == ReviewRequestType::Team,
            };
            if matches_inbox_type {
                chip_matched.push(pr);
            }
        }

        (query_matched, direct_count, team_count, chip_matched)
    }

    pub fn filtered_prs(&self) -> Vec<&GitHubPullRequestSummary> {
        self.filtered_prs_with_counts().3
    }

    pub fn persist_settings(&mut self, tx: &mut Tx) {
        let exp = self.settings_export_dir_edit.text.trim().to_string();
        self.settings.review_export_directory = if exp.is_empty() { None } else { Some(exp) };

        let mod_text = self.settings_model_edit.text.trim().to_string();
        self.settings.model = if mod_text.is_empty() {
            None
        } else {
            Some(mod_text)
        };

        match save_app_settings(&self.settings) {
            Ok(saved) => {
                self.settings = saved;
                self.discard_settings_edits();
                self.sync_selected_instruction();
                if self.is_remote_configured() && self.remote_sse_stop.is_none() {
                    self.start_remote_sse();
                }
                self.sync_remote_preferences();
                self.push_toast(Tone::Success, "Settings saved", None, tx);
            }
            Err(err) => {
                self.log_error("Save settings", &err);
                self.push_toast(Tone::Error, "Failed to save settings", Some(err), tx);
            }
        }
    }

    pub fn select_code_agent(&mut self, agent: CodeAgent) {
        self.settings.code_agent = agent;
        self.settings_model_filter_edit = TextEdit::new("");
        self.settings_model_provider_filter = None;

        // Immediately apply cached CLI list or fast static preview without blocking the UI thread
        let initial = list_available_models_preview(agent);
        self.models = initial.models;
        self.models_warning = initial.warning;

        // Auto-select a valid model for this agent
        let valid = self
            .settings
            .model
            .as_deref()
            .is_some_and(|cur| self.models.iter().any(|m| m.id == cur));
        if !valid {
            let def = self
                .models
                .first()
                .map(|m| m.id.clone())
                .unwrap_or_else(|| default_model_for_agent(agent).to_string());
            self.settings.model = Some(def.clone());
            self.settings_model_edit = TextEdit::new(def);
        } else if let Some(cur) = &self.settings.model {
            self.settings_model_edit = TextEdit::new(cur.clone());
        }

        if !self.is_headless_scene {
            save_app_settings_async(self.settings.clone());
        }

        if let Some(w) = &self.waker {
            w();
        }

        if cached_models_if_fresh(agent).is_none() && !self.is_headless_scene {
            let active = agent;
            self.models_loading = true;
            self.spawn_bg(move |tx, waker| {
                let result = list_available_models(active);
                let _ = tx.send(BackgroundMsg::ModelsLoaded {
                    agent: active,
                    result,
                });
                if let Some(w) = waker {
                    w();
                }
            });
        } else {
            self.models_loading = false;
        }
    }

    pub fn select_model(&mut self, model_id: &str) {
        let trimmed = model_id.trim();
        self.settings.model = Some(trimmed.to_string());
        self.settings_model_edit = TextEdit::new(trimmed);
        if !self.is_headless_scene {
            save_app_settings_async(self.settings.clone());
        }
        if let Some(w) = &self.waker {
            w();
        }
    }

    pub fn trigger_github_login(&mut self) {
        if self.auth_loading {
            return;
        }
        self.auth_loading = true;
        self.auth.error = None;
        self.login_output.clear();
        self.spawn_bg(|tx, waker| {
            let line_tx = tx.clone();
            let line_waker = waker.clone();
            let auth = start_github_login_streaming(None, move |line| {
                let _ = line_tx.send(BackgroundMsg::AuthLoginLine(line.to_string()));
                if let Some(w) = &line_waker {
                    w();
                }
            })
            .unwrap_or_else(|err| GitHubAuthState {
                cli_installed: !err.to_lowercase().contains("not found"),
                authenticated: false,
                username: None,
                error: Some(err),
            });
            let _ = tx.send(BackgroundMsg::AuthChecked(auth));
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn trigger_clear_cache(&mut self) {
        self.modal = ActiveModal::None;
        self.spawn_bg(|tx, waker| {
            let res = clear_all_caches();
            let _ = tx.send(BackgroundMsg::CacheCleared(res));
            if let Some(w) = waker {
                w();
            }
        });
    }

    fn apply_diff_jump(&mut self, jump: &PendingDiffJump, tx: &mut Tx) -> bool {
        let Some(file_idx) = find_file_index(self.diff.files(), &jump.path) else {
            return false;
        };
        let was_collapsed = self.diff.collapsed(file_idx);
        if was_collapsed {
            self.diff.set_collapsed(file_idx, false);
        }
        let matched_path = self.diff.files()[file_idx].path().to_string();
        self.file_tree.select(&matched_path);
        self.active_visible_diff_path = Some(matched_path);
        let resolved_line = jump
            .target_line
            .and_then(|line| resolve_diff_line(&self.diff.files()[file_idx], line));
        match resolved_line {
            Some(line_ref) => self.diff.scroll_to_line(file_idx, line_ref, tx),
            None => self.diff.scroll_to_file(file_idx, tx),
        }
        was_collapsed
    }

    pub fn jump_to_file_in_diff(&mut self, path: &str, tx: &mut Tx) {
        if find_file_index(self.diff.files(), path).is_none() && !self.diff_loading {
            return;
        }
        let jump = PendingDiffJump {
            path: path.to_string(),
            target_line: None,
        };
        let switching_tab = self.active_tab != WorkspaceTab::Changes;
        self.active_tab = WorkspaceTab::Changes;
        if self.diff.files().is_empty() && self.diff_loading {
            self.pending_diff_jump = Some(jump);
            return;
        }
        let expanded = self.apply_diff_jump(&jump, tx);
        if switching_tab || expanded {
            self.pending_diff_jump = Some(jump);
            tx.wake_after(std::time::Duration::from_millis(16));
        }
    }

    pub fn jump_to_finding_in_diff(&mut self, finding_id: &str, tx: &mut Tx) {
        let Some(review) = &self.active_review else {
            return;
        };
        let Some(finding) = review.findings.iter().find(|f| f.id == finding_id) else {
            return;
        };
        let path = finding.file_path.clone();
        let target_line = finding.target_line();
        if path.trim().is_empty() {
            return;
        }
        if find_file_index(self.diff.files(), &path).is_none() && !self.diff_loading {
            return;
        }
        let jump = PendingDiffJump { path, target_line };
        let switching_tab = self.active_tab != WorkspaceTab::Changes;
        self.active_tab = WorkspaceTab::Changes;
        if self.diff.files().is_empty() && self.diff_loading {
            self.pending_diff_jump = Some(jump);
            return;
        }
        let expanded = self.apply_diff_jump(&jump, tx);
        if switching_tab || expanded {
            self.pending_diff_jump = Some(jump);
            tx.wake_after(std::time::Duration::from_millis(16));
        }
    }

    pub fn drain_pending_diff_jump(&mut self, tx: &mut Tx) -> bool {
        if self.active_tab != WorkspaceTab::Changes {
            self.pending_diff_jump = None;
            return false;
        }
        if self.diff.files().is_empty() && self.diff_loading {
            return false;
        }
        if let Some(jump) = self.pending_diff_jump.take() {
            self.apply_diff_jump(&jump, tx);
            return true;
        }
        false
    }

    pub fn current_panel_layout(&self) -> PanelLayoutState {
        PanelLayoutState {
            sidebar_width: (self.sidebar.width().round() as u32)
                .clamp(SIDEBAR_MIN_WIDTH as u32, SIDEBAR_MAX_WIDTH as u32),
            sidebar_open: self.sidebar.is_open(),
            inspector_width: (self.inspector.width().round() as u32)
                .clamp(INSPECTOR_MIN_WIDTH as u32, INSPECTOR_MAX_WIDTH as u32),
            inspector_open: self.inspector.is_open(),
        }
    }

    pub fn persist_panel_layout_if_changed(&mut self, tx: &mut Tx) {
        if self.is_headless_scene {
            return;
        }
        if self.sidebar.is_resizing() || self.inspector.is_resizing() {
            // Ensure a final flush happens shortly after the user releases the drag handle.
            tx.wake_after(std::time::Duration::from_millis(60));
        }
        let current = self.current_panel_layout();
        if current != self.last_saved_panel_layout {
            self.last_saved_panel_layout = current;
            save_panel_layout_async(current);
        }
    }

    // -----------------------------------------------------------------------
    // Demo Scenes for Headless Snapshots & Immediate Preview
    // -----------------------------------------------------------------------
    pub fn load_demo_scene(&mut self, scene: &str) {
        self.is_headless_scene = true;
        self.sidebar = PaneState::new(SIDEBAR_DEFAULT_WIDTH)
            .range(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
        self.inspector = PaneState::new(INSPECTOR_DEFAULT_WIDTH)
            .range(INSPECTOR_MIN_WIDTH, INSPECTOR_MAX_WIDTH);
        self.last_saved_panel_layout = self.current_panel_layout();
        self.instruction_editor_read_mode = false;
        self.auth_loading = false;
        self.inbox_loading = false;
        self.inbox_error = None;
        self.pr_loading = false;
        self.diff_loading = false;
        self.pending_diff = None;
        self.pending_diff_jump = None;
        self.selected_pr_summary = None;
        self.pr_error = None;
        self.review_generation_error = None;
        self.review_cancel_flag = None;
        self.review_finding_edit = None;
        self.instruction_select_open = false;
        self.review_menu_open = false;
        self.local_reviewed_pr_keys.clear();
        self.active_pr_discarded_findings.clear();
        self.login_output.clear();
        self.sync_selected_instruction();
        self.auth = GitHubAuthState {
            cli_installed: true,
            authenticated: true,
            username: Some("tiago".into()),
            error: None,
        };
        self.agents = vec![
            AgentAvailability {
                id: CodeAgent::Pi,
                installed: true,
                ready: true,
                reason: None,
            },
            AgentAvailability {
                id: CodeAgent::Claude,
                installed: true,
                ready: true,
                reason: None,
            },
            AgentAvailability {
                id: CodeAgent::Opencode,
                installed: true,
                ready: true,
                reason: None,
            },
            AgentAvailability {
                id: CodeAgent::Codex,
                installed: true,
                ready: false,
                reason: Some("Set OPENAI_API_KEY or run codex login.".into()),
            },
        ];
        self.models = list_available_models(self.settings.code_agent).models;
        self.cache_stats = CacheStats {
            pull_request_details: 18,
            pull_request_diffs: 14,
            generated_reviews: 9,
            cached_repos: 3,
            cached_worktrees: 1,
        };

        self.inbox_prs = vec![
            GitHubPullRequestSummary {
                id: "PR_1".into(),
                number: 142,
                title: "feat(diff): virtualized side-by-side split diff & inline review anchors".into(),
                repo: "anomalyco/rune".into(),
                author: " rekram1-node".trim().into(),
                url: "https://github.com/anomalyco/rune/pull/142".into(),
                updated_at: "12m ago".into(),
                is_draft: false,
                review_request_type: ReviewRequestType::Direct,
                requested_reviewers: vec!["tiago".into()],
            },
            GitHubPullRequestSummary {
                id: "PR_2".into(),
                number: 139,
                title: "fix(shell): clamp split pane resize handle inside window bounds".into(),
                repo: "anomalyco/rune".into(),
                author: "thdxr".into(),
                url: "https://github.com/anomalyco/rune/pull/139".into(),
                updated_at: "1h ago".into(),
                is_draft: false,
                review_request_type: ReviewRequestType::Direct,
                requested_reviewers: vec!["tiago".into()],
            },
            GitHubPullRequestSummary {
                id: "PR_3".into(),
                number: 88,
                title: "refactor(agent): stream NDJSON review checkpoints from Claude & OpenCode".into(),
                repo: " anomalyco/opencode".trim().into(),
                author: "adamdotdev".into(),
                url: "https://github.com/anomalyco/opencode/pull/88".into(),
                updated_at: "3h ago".into(),
                is_draft: true,
                review_request_type: ReviewRequestType::Team,
                requested_reviewers: vec!["core-team".into()],
            },
            GitHubPullRequestSummary {
                id: "PR_4".into(),
                number: 51,
                title: "perf(gpu): batch glyph atlas uploads per frame".into(),
                repo: "anomalyco/rune".into(),
                author: "fwang".into(),
                url: "https://github.com/anomalyco/rune/pull/51".into(),
                updated_at: "yesterday".into(),
                is_draft: false,
                review_request_type: ReviewRequestType::Team,
                requested_reviewers: vec!["ui-team".into()],
            },
        ];

        self.selected_pr_key = Some("anomalyco/rune#142".into());

        let demo_diff = r#"diff --git a/crates/rune-kit/src/diff/state.rs b/crates/rune-kit/src/diff/state.rs
index 4a19b2c..9f81d0e 100644
--- a/crates/rune-kit/src/diff/state.rs
+++ b/crates/rune-kit/src/diff/state.rs
@@ -382,11 +382,19 @@ impl DiffState {
     pub fn annotations(&self) -> &[Annotation] {
         &self.annotations
     }
 
     /// Show these annotations under their lines, in order where several share a line.
     pub fn set_annotations(&mut self, annotations: Vec<Annotation>) {
-        self.annotations = annotations;
-        self.index_annotations();
+        let changed = self.annotations != annotations;
+        self.annotations = annotations;
+        if changed {
+            self.index_annotations();
+            self.rebuild();
+        }
         self.rev += 1;
     }
 
+    pub fn clear_annotations_for_file(&mut self, file: usize) {
+        let next: Vec<_> = self.annotations.drain(..).filter(|a| a.file != file).collect();
+        self.set_annotations(next);
+    }
diff --git a/crates/rune-kit/src/diff/view.rs b/crates/rune-kit/src/diff/view.rs
index 71c280a..e3b4912 100644
--- a/crates/rune-kit/src/diff/view.rs
+++ b/crates/rune-kit/src/diff/view.rs
@@ -114,8 +114,14 @@ impl<'a, S: 'static> DiffView<'a, S> {
     pub fn build(self, s: &S, k: &Kit) -> El<S> {
         let state = (self.get)(s);
-        let mode = state.mode();
+        let mode = state.mode();
+        let total_files = state.files().len();
+        if total_files == 0 {
+            return rune::flex().grow(1.0).into();
+        }
         self.render_virtual_rows(s, k, mode)
     }
 }
diff --git a/src/policy.rs b/src/policy.rs
new file mode 100644
index 0000000..c12a881
--- /dev/null
+++ b/src/policy.rs
@@ -0,0 +1,18 @@
+use crate::model::{ReviewFinding, ReviewSeverity};
+
+pub const MIN_INLINE_CONFIDENCE: f64 = 0.72;
+
+pub fn is_publishable_finding(finding: &ReviewFinding) -> bool {
+    if finding.file_path.trim().is_empty() {
+        return false;
+    }
+    let Some(start) = finding.line_start else {
+        return false;
+    };
+    if start == 0 {
+        return false;
+    }
+    matches!(
+        finding.severity,
+        ReviewSeverity::Critical | ReviewSeverity::High | ReviewSeverity::Medium
+    ) && finding.confidence >= MIN_INLINE_CONFIDENCE
+}
"#;

        let details = GitHubPullRequestDetails {
            repo: "anomalyco/rune".into(),
            pull_request_number: 142,
            title: "feat(diff): virtualized side-by-side split diff & inline review anchors".into(),
            author: "rekram1-node".into(),
            url: "https://github.com/anomalyco/rune/pull/142".into(),
            body: r#"## Summary

Adds **side-by-side Split Diff** mode alongside Unified diff and attaches inline review annotations directly beneath diff rows.

### Key Changes
- Rebuilds virtual row offsets when `DiffState::set_annotations` mutates line attachments.
- Adds `clear_annotations_for_file` helper to scope cleanup per file.
- Introduces `policy::is_publishable_finding` to gate automated GitHub inline comments by severity (`critical`, `high`, `medium`) and confidence (`>= 0.72`).

### Verification
- Tested headless snapshots in both `Unified` and `Split` modes.
- Verified keyboard navigation (`j` / `k` between hunks, `]` / `[` between files)."#
                .into(),
            state: "OPEN".into(),
            is_draft: false,
            head_sha: "9f81d0e44c21a8b".into(),
            head_ref_name: "feat/split-diff-anchors".into(),
            base_ref_name: "main".into(),
            changed_files_count: 3,
            additions: 36,
            deletions: 3,
            review_decision: Some("REVIEW_REQUIRED".into()),
            reviews: vec![GitHubPullRequestReview {
                author: "thdxr".into(),
                state: "COMMENTED".into(),
                body: String::new(),
                submitted_at: Some("2026-03-01T14:20:00Z".into()),
            }],
            review_requests: vec![
                GitHubPullRequestReviewRequest {
                    login: "tiago".into(),
                    kind: "user".into(),
                },
                GitHubPullRequestReviewRequest {
                    login: "ui-core".into(),
                    kind: "team".into(),
                },
            ],
            review_threads: vec![GitHubPullRequestReviewThread {
                id: "PRRT_1".into(),
                path: Some("crates/rune-kit/src/diff/view.rs".into()),
                line: Some(118),
                is_resolved: false,
                is_outdated: false,
                comments: vec![GitHubThreadComment {
                    author: "thdxr".into(),
                    body: "Should we still render the empty-state placeholder through the kit theme when `total_files == 0`?".into(),
                    created_at: Some("10m ago".into()),
                    url: Some("https://github.com/anomalyco/rune/pull/142#discussion_r1".into()),
                }],
            }],
            comments: Vec::new(),
            files: vec![
                ChangedFile {
                    path: "crates/rune-kit/src/diff/state.rs".into(),
                    additions: 12,
                    deletions: 2,
                },
                ChangedFile {
                    path: "crates/rune-kit/src/diff/view.rs".into(),
                    additions: 6,
                    deletions: 1,
                },
                ChangedFile {
                    path: "src/policy.rs".into(),
                    additions: 18,
                    deletions: 0,
                },
            ],
            diff: demo_diff.into(),
            diff_error: None,
        };

        let review = GeneratedReview {
            summary: "The virtualized annotation indexing and policy gating are well-structured, but `clear_annotations_for_file` in `crates/rune-kit/src/diff/state.rs` drains `self.annotations` in-place before passing `next` to `set_annotations`, which causes `let changed = self.annotations != annotations` to compare against an already-emptied vector when `next` is also empty.".into(),
            publishable_body: "Found one bug in `DiffState::clear_annotations_for_file` where `drain(..)` empties `self.annotations` prior to the equality check in `set_annotations`. Otherwise the split diff virtualization and policy checks look solid.".into(),
            verdict_recommendation: VerdictRecommendation::RequestChanges,
            severity: ReviewSeverity::High,
            findings: vec![
                ReviewFinding {
                    id: "f-drain-bug".into(),
                    severity: ReviewSeverity::High,
                    title: "`drain(..)` before `set_annotations` skips rebuild when clearing the last annotation".into(),
                    file_path: "crates/rune-kit/src/diff/state.rs".into(),
                    line_start: Some(397),
                    line_end: Some(400),
                    code_snippet: Some("let next: Vec<_> = self.annotations.drain(..).filter(|a| a.file != file).collect();\nself.set_annotations(next);".into()),
                    body: "Because `self.annotations.drain(..)` empties `self.annotations` before calling `self.set_annotations(next)`, if all existing annotations belonged to `file`, both `self.annotations` and `next` are empty (`vec![] == vec![]`), so `changed` evaluates to `false` and `index_annotations()` / `rebuild()` are skipped!".into(),
                    suggested_comment_body: Some("Avoid draining `self.annotations` before calling `set_annotations`; otherwise removing the last annotation in `self.annotations` makes `self.annotations == next` (`[] == []`) and skips `index_annotations()` and `rebuild()`.".into()),
                    fix_suggestion: Some("    pub fn clear_annotations_for_file(&mut self, file: usize) {\n        let next: Vec<_> = self.annotations.iter().filter(|a| a.file != file).cloned().collect();\n        self.set_annotations(next);\n    }".into()),
                    confidence: 0.96,
                    publication: None,
                },
                ReviewFinding {
                    id: "f-line-end-check".into(),
                    severity: ReviewSeverity::Medium,
                    title: "Validate `line_end >= line_start` when multiline range is provided".into(),
                    file_path: "src/policy.rs".into(),
                    line_start: Some(9),
                    line_end: Some(14),
                    code_snippet: None,
                    body: "If an agent emits `lineEnd < lineStart`, GitHub's review comment API rejects the request with `422 Unprocessable Entity`.".into(),
                    suggested_comment_body: Some("Guard against inverted line ranges (`line_end < line_start`) before marking a finding publishable.".into()),
                    fix_suggestion: Some("    if let Some(end) = finding.line_end {\n        if end < start {\n            return false;\n        }\n    }".into()),
                    confidence: 0.88,
                    publication: None,
                },
                ReviewFinding {
                    id: "f-empty-view-note".into(),
                    severity: ReviewSeverity::Low,
                    title: "Empty diff fallback returns bare flex container".into(),
                    file_path: "crates/rune-kit/src/diff/view.rs".into(),
                    line_start: Some(119),
                    line_end: Some(121),
                    code_snippet: None,
                    body: "Returning an empty flex container is safe, though callers may want a themed empty-state message.".into(),
                    suggested_comment_body: None,
                    fix_suggestion: None,
                    confidence: 0.65,
                    publication: None,
                },
            ],
            inline_comments: Vec::new(),
            raw_output: String::new(),
            model_label: "Pi (claude-sonnet-4-5)".into(),
            generated_at: "2026-03-01T14:25:00Z".into(),
            reviewed_head_sha: "9f81d0e44c21a8b".into(),
            diff_was_truncated: false,
            context_mode: Some(ReviewContextMode::LocalWorktree),
            source: Some(ReviewSource::Cloud),
        };

        self.review_transcript = vec![
            TranscriptEntry {
                kind: TranscriptKind::Prompt,
                text: "Prepared review prompt for anomalyco/rune#142 (3 files, +36 / -3) using Pi.".into(),
            },
            TranscriptEntry {
                kind: TranscriptKind::Thought,
                text: "Inspecting `DiffState::set_annotations` and `clear_annotations_for_file` state transitions.".into(),
            },
            TranscriptEntry {
                kind: TranscriptKind::Check {
                    target: Some("crates/rune-kit/src/diff/state.rs".into()),
                },
                text: "Checked mutation invariant on `self.annotations` and `by_line` index.".into(),
            },
            TranscriptEntry {
                kind: TranscriptKind::Finding {
                    severity: Some(ReviewSeverity::High),
                },
                text: "`drain(..)` before `set_annotations` skips rebuild when clearing the last annotation (crates/rune-kit/src/diff/state.rs)".into(),
            },
            TranscriptEntry {
                kind: TranscriptKind::Check {
                    target: Some("src/policy.rs".into()),
                },
                text: "Verified confidence threshold and line range invariants.".into(),
            },
            TranscriptEntry {
                kind: TranscriptKind::Summary,
                text: "Found 1 high-severity bug and 1 medium validation improvement.".into(),
            },
        ];

        self.apply_loaded_pr(details, Some(review));
        self.seed_demo_remote_state();

        self.screen = Screen::Workspace;
        self.active_tab = WorkspaceTab::Changes;
        self.inspector_tab = InspectorTab::Files;
        self.activity_drawer_open = false;
        self.review_generating_key = None;
        self.inline_composer = None;

        match scene {
            "overview" => {
                self.active_tab = WorkspaceTab::Overview;
                self.inspector_tab = InspectorTab::Reviewers;
            }
            "changes" | "default" => {
                self.active_tab = WorkspaceTab::Changes;
                self.diff.set_mode(DiffMode::Unified);
                self.inspector_tab = InspectorTab::Files;
            }
            "changes-split" => {
                self.active_tab = WorkspaceTab::Changes;
                self.diff.set_mode(DiffMode::Split);
                self.inspector_tab = InspectorTab::Findings;
            }
            "composer" => {
                self.active_tab = WorkspaceTab::Changes;
                self.diff.set_mode(DiffMode::Unified);
                let range = LineRange::line(0, LineRef::new(Side::New, 390));
                self.diff.set_selection(Some(range));
                self.inline_composer = Some(InlineComposerTarget::NewComment {
                    file_idx: 0,
                    range,
                });
                self.inline_comment_edit = TextEdit::new(
                    "Good catch — let's also add a unit test covering clearing the last annotation.",
                );
                self.rebuild_diff_annotations();
            }
            "review" => {
                self.active_tab = WorkspaceTab::Review;
                self.inspector_tab = InspectorTab::Findings;
                self.seed_demo_follow_ups();
            }
            "review-clean" => {
                if let Some(review) = &mut self.active_review {
                    review.findings.clear();
                    review.inline_comments.clear();
                    review.verdict_recommendation = VerdictRecommendation::Approve;
                    review.severity = ReviewSeverity::Info;
                    review.summary = "Small, focused change. Permission checks and edge cases are covered by unit tests with no blocking issues.".into();
                    review.publishable_body.clear();
                }
                self.active_follow_ups.clear();
                self.active_pr_remote_review = self.active_review.clone();
                self.review_body_edit = TextEdit::new("");
                self.active_tab = WorkspaceTab::Review;
                self.inspector_tab = InspectorTab::Files;
                self.recompute_finding_indices();
                self.rebuild_file_tree();
                self.rebuild_diff_annotations();
            }
            "modal" => {
                if let Some(pr) = &mut self.active_pr {
                    pr.repo = "px-center/px-mobile-motorista".into();
                    pr.pull_request_number = 2245;
                }
                self.active_tab = WorkspaceTab::Review;
                self.inspector_tab = InspectorTab::Findings;
                self.modal = ActiveModal::ConfirmSubmitReview {
                    event: ReviewSubmitEvent::Approve,
                };
            }
            "generating" => {
                self.active_tab = WorkspaceTab::Changes;
                self.review_generating_key = Some("anomalyco/rune#142".into());
                self.review_stream_bytes = 4_820;
                self.activity_drawer_open = true;
            }
            "loading" => {
                self.selected_pr_summary = self.inbox_prs.first().cloned();
                self.inbox_prs.clear();
                self.inbox_loading = true;
                self.auth_loading = true;
                self.auth.authenticated = false;
                self.auth.username = None;
                self.active_pr = None;
                self.active_review = None;
                self.diff = DiffState::new(Vec::new());
                self.rebuild_file_tree();
                self.pr_loading = true;
                self.diff_loading = true;
                self.active_tab = WorkspaceTab::Overview;
                self.inspector_tab = InspectorTab::Files;
            }
            "settings" => {
                self.screen = Screen::Settings;
                self.settings_tab = SettingsTab::General;
            }
            "settings-models" => {
                self.screen = Screen::Settings;
                self.settings_tab = SettingsTab::Agent;
                self.settings_model_filter_edit = TextEdit::new("");
                self.settings_model_provider_filter = None;
                if self.models.len() < 8 {
                    let demo_models = vec![
                        ModelOption {
                            id: "google/gemini-3.8-flash".into(),
                            label: "Gemini 3.8 Flash".into(),
                            provider: Some("google".into()),
                        },
                        ModelOption {
                            id: "google/gemini-2.5-pro".into(),
                            label: "Gemini 2.5 Pro".into(),
                            provider: Some("google".into()),
                        },
                        ModelOption {
                            id: "google/gemini-2.5-flash".into(),
                            label: "Gemini 2.5 Flash".into(),
                            provider: Some("google".into()),
                        },
                        ModelOption {
                            id: "anthropic/claude-opus-4-6".into(),
                            label: "Claude Opus 4.6".into(),
                            provider: Some("anthropic".into()),
                        },
                        ModelOption {
                            id: "anthropic/claude-sonnet-4-5".into(),
                            label: "Claude Sonnet 4.5".into(),
                            provider: Some("anthropic".into()),
                        },
                        ModelOption {
                            id: "anthropic/claude-haiku-4-5".into(),
                            label: "Claude Haiku 4.5".into(),
                            provider: Some("anthropic".into()),
                        },
                        ModelOption {
                            id: "openai/gpt-5.2".into(),
                            label: "GPT-5.2".into(),
                            provider: Some("openai".into()),
                        },
                        ModelOption {
                            id: "openai/gpt-5.2-codex".into(),
                            label: "GPT-5.2 Codex".into(),
                            provider: Some("openai".into()),
                        },
                        ModelOption {
                            id: "openai/gpt-4.1-mini".into(),
                            label: "GPT-4.1 Mini".into(),
                            provider: Some("openai".into()),
                        },
                        ModelOption {
                            id: "kiro/claude-opus-5-5".into(),
                            label: "Claude Opus 5.5".into(),
                            provider: Some("kiro".into()),
                        },
                        ModelOption {
                            id: "kiro/claude-sonnet-5-5".into(),
                            label: "Claude Sonnet 5.5".into(),
                            provider: Some("kiro".into()),
                        },
                        ModelOption {
                            id: "kiro/deepseek-3-2".into(),
                            label: "DeepSeek 3.2".into(),
                            provider: Some("kiro".into()),
                        },
                        ModelOption {
                            id: "kiro/qwen3-coder-next".into(),
                            label: "Qwen3 Coder Next".into(),
                            provider: Some("kiro".into()),
                        },
                        ModelOption {
                            id: "kiro/minimax-m2-5".into(),
                            label: "MiniMax M2.5".into(),
                            provider: Some("kiro".into()),
                        },
                    ];
                    self.models = demo_models;
                }
            }
            "onboarding" => {
                self.screen = Screen::Onboarding;
                self.onboarding_step = 0;
                // First run: server reachable (OAuth ready) but not signed in yet.
                self.settings.remote_enabled = true;
                self.settings.remote_session_token = None;
                self.settings.remote_github_login = None;
                self.remote_connection = RemoteConnectionState::Disconnected;
                self.remote_me = None;
                self.remote_inbox_by_key.clear();
            }
            "onboarding-connect" => {
                self.screen = Screen::Onboarding;
                self.onboarding_step = 1;
                self.settings.remote_enabled = true;
                self.settings.remote_session_token = None;
                self.settings.remote_github_login = None;
                self.remote_connection = RemoteConnectionState::Disconnected;
                self.remote_me = None;
                self.remote_inbox_by_key.clear();
            }
            "onboarding-local" => {
                self.screen = Screen::Onboarding;
                self.onboarding_step = 1;
                self.settings.remote_enabled = false;
                self.settings.remote_session_token = None;
                self.settings.remote_github_login = None;
                self.remote_connection = RemoteConnectionState::Disconnected;
                self.remote_health = None;
                self.remote_me = None;
                self.remote_inbox_by_key.clear();
                self.auth.authenticated = true;
                self.auth.username = Some("tiago".into());
            }
            "toasts" => {
                self.seed_demo_toast_stack(false);
            }
            "toasts-expanded" => {
                self.seed_demo_toast_stack(true);
            }
            _ => {}
        }
    }

    /// Connected Coolify reviewer server with a pre-review status on every demo PR.
    fn seed_demo_remote_state(&mut self) {
        let url = "https://reviewer.coolify.internal";
        self.settings.remote_enabled = true;
        self.settings.remote_server_url = Some(url.into());
        self.settings.remote_session_token = Some("demo-session-token".into());
        self.settings.remote_github_login = Some("tiago".into());
        self.remote_server_url_edit = TextEdit::new(url);
        self.remote_connection = RemoteConnectionState::Connected;
        self.remote_health = Some(RemoteHealthResponse {
            status: "ok".into(),
            version: "0.4.2".into(),
            watcher_active: true,
            authenticated_user: Some("tiago".into()),
            oauth_configured: true,
        });
        self.remote_me = Some(RemoteMeResponse {
            github_login: "tiago".into(),
            watcher_active: true,
            poll_interval_secs: 60,
            tracked_pr_count: 4,
            ready_review_count: 1,
        });
        self.remote_auth_busy = false;
        self.remote_auth_status = None;
        self.remote_auth_error = None;

        let statuses = [
            (RemoteReviewStatus::Ready, 3, 1, true),
            (RemoteReviewStatus::Reviewing, 0, 0, true),
            (RemoteReviewStatus::Queued, 0, 0, false),
            (RemoteReviewStatus::Stale, 2, 0, true),
        ];
        self.remote_inbox_by_key = self
            .inbox_prs
            .iter()
            .zip(statuses)
            .map(|(pr, (status, findings, high, has_session))| {
                let item = RemoteInboxItem {
                    summary: pr.clone(),
                    head_sha: "9f81d0e44c21a8b".into(),
                    review_status: status,
                    last_reviewed_sha: (status == RemoteReviewStatus::Ready
                        || status == RemoteReviewStatus::Stale)
                        .then(|| "9f81d0e44c21a8b".into()),
                    finding_count: findings,
                    high_or_critical_count: high,
                    verdict_recommendation: (status == RemoteReviewStatus::Ready)
                        .then_some(VerdictRecommendation::RequestChanges),
                    has_session,
                    review_error: None,
                    updated_at: Some("2026-03-01T14:25:00Z".into()),
                };
                (normalized_pr_key(&item.key()), item)
            })
            .collect();

        self.active_pr_remote_status = RemoteReviewStatus::Ready;
        self.active_pr_has_remote_session = true;
        self.active_pr_remote_review_error = None;
        self.active_pr_remote_review = self.active_review.clone();
    }

    /// A short follow-up thread mixing the remote Pi session and a local fork.
    fn seed_demo_follow_ups(&mut self) {
        self.active_follow_ups = vec![
            FollowUpMessage {
                id: "fu-1".into(),
                role: FollowUpRole::User,
                origin: FollowUpOrigin::Remote,
                text: "Is the `drain(..)` bug reachable from the split diff view, or only when clearing annotations programmatically?".into(),
                created_at: "14:31".into(),
            },
            FollowUpMessage {
                id: "fu-2".into(),
                role: FollowUpRole::Assistant,
                origin: FollowUpOrigin::Remote,
                text: "It is reachable from the UI: `DiffView` calls `clear_annotations_for_file` when a file's last inline comment is resolved, so the virtual rows keep the stale annotation height until the next full rebuild.".into(),
                created_at: "14:32".into(),
            },
            FollowUpMessage {
                id: "fu-3".into(),
                role: FollowUpRole::User,
                origin: FollowUpOrigin::Local,
                text: "Check my local branch: does `tests/diff_state.rs` already cover clearing the last annotation?".into(),
                created_at: "14:36".into(),
            },
            FollowUpMessage {
                id: "fu-4".into(),
                role: FollowUpRole::Assistant,
                origin: FollowUpOrigin::Local,
                text: "No. `tests/diff_state.rs` only covers replacing annotations. A test that adds one annotation, clears its file, and asserts `rows().len()` shrinks would catch this.".into(),
                created_at: "14:37".into(),
            },
        ];
        self.follow_up_edit =
            TextEdit::new("Draft that test so I can paste it into the review comment.");
        self.follow_up_sending = false;
        self.follow_up_streaming_id = None;
        self.follow_up_streaming_text.clear();
        self.follow_up_status = None;
    }

    fn seed_demo_toast_stack(&mut self, expanded: bool) {
        let mut tx = Tx::default();
        self.push_toast_with_duration(
            Tone::Info,
            "Synced 12 pull requests",
            Some("Updated anomalyco/opencode and anomalyco/rune inboxes.".into()),
            None,
            &mut tx,
        );
        self.push_toast_with_duration(
            Tone::Success,
            "AI review ready",
            Some("Identified 3 finding(s) on anomalyco/opencode#142.".into()),
            None,
            &mut tx,
        );
        self.push_toast_with_duration(
            Tone::Error,
            "AI review generation failed",
            Some("Pi timed out waiting for tool output.".into()),
            None,
            &mut tx,
        );
        if expanded {
            self.set_toast_hover(true, &mut tx);
        }
    }
}

// ---------------------------------------------------------------------------
// Remote reviewer server integration
// ---------------------------------------------------------------------------

const MAX_TRANSCRIPT_ENTRIES: usize = 500;
const OAUTH_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
const OAUTH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

fn wake(waker: &Option<Waker>) {
    if let Some(w) = waker {
        w();
    }
}

/// Case-insensitive PR key comparison (`owner/repo#123` vs `Owner/Repo#123`).
fn pr_key_eq(a: Option<&str>, b: Option<&str>) -> bool {
    matches!((a, b), (Some(x), Some(y)) if x.eq_ignore_ascii_case(y))
}

fn normalized_pr_key(key: &str) -> String {
    key.to_ascii_lowercase()
}

fn is_access_pending_message(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("waiting for admin approval") || lower.contains("access requested for @")
}

/// Splits `owner/repo#123` into its repo and number.
pub fn split_pr_key(key: &str) -> Option<(String, u64)> {
    let (repo, num) = key.rsplit_once('#')?;
    let number = num.parse::<u64>().ok()?;
    (!repo.is_empty() && number > 0).then(|| (repo.to_string(), number))
}

/// Picks between a locally stored review and the server's review for the same
/// PR. The newer `generatedAt` wins (local wins ties, preserving user edits).
/// When the remote review is adopted, publication state already recorded
/// locally is carried over by finding id. Returns `(review, adopted_remote)`.
pub fn merge_remote_review(
    local: Option<GeneratedReview>,
    remote: Option<GeneratedReview>,
) -> (Option<GeneratedReview>, bool) {
    match (local, remote) {
        (local, None) => (local, false),
        (None, Some(remote)) => (Some(remote), true),
        (Some(mut local), Some(mut remote)) => {
            if local.generated_at >= remote.generated_at {
                if local.source.is_none()
                    && local.generated_at == remote.generated_at
                    && local.reviewed_head_sha == remote.reviewed_head_sha
                {
                    local.source = Some(ReviewSource::Cloud);
                }
                return (Some(local), false);
            }
            for finding in &mut remote.findings {
                if finding.publication.is_none()
                    && let Some(prev) = local.findings.iter().find(|f| {
                        f.publication.is_some()
                            && f.file_path.trim().eq_ignore_ascii_case(finding.file_path.trim())
                            && f.target_line() == finding.target_line()
                            && f.comment_body().trim() == finding.comment_body().trim()
                    })
                {
                    finding.publication = prev.publication.clone();
                }
            }
            (Some(remote), true)
        }
    }
}

impl AppState {
    /// Case-insensitive lookup for a PR's remote inbox item.
    pub fn remote_inbox_item(&self, pr_key: &str) -> Option<&RemoteInboxItem> {
        self.remote_inbox_by_key.get(&normalized_pr_key(pr_key))
    }

    /// Built-in default server URL (overridable by `REVIEWER_AGENT_SERVER_URL` or saved setting).
    pub fn effective_remote_server_url(&self) -> String {
        if let Ok(env_url) = std::env::var("REVIEWER_AGENT_SERVER_URL") {
            let trimmed = env_url.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if let Some(saved) = self
            .settings
            .remote_server_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return saved.to_string();
        }
        DEFAULT_REMOTE_SERVER_URL.to_string()
    }

    /// True when cloud pre-reviews are enabled and signed in.
    pub fn is_remote_configured(&self) -> bool {
        self.settings.remote_enabled
            && self
                .settings
                .remote_session_token
                .as_deref()
                .is_some_and(|t| !t.trim().is_empty())
    }

    /// Authenticated client for background work, or `None` in local-only mode.
    fn remote_client(&self) -> Option<RemoteClient> {
        if self.is_headless_scene || !self.is_remote_configured() {
            return None;
        }
        RemoteClient::new(
            &self.effective_remote_server_url(),
            self.settings.remote_session_token.as_deref(),
        )
        .ok()
    }

    /// Normalized server URL used for health checks and auth.
    fn remote_url_candidate(&self) -> Result<String, String> {
        normalize_base_url(&self.effective_remote_server_url())
    }

    fn apply_inbox_list(&mut self, list: Vec<GitHubPullRequestSummary>) {
        self.inbox_error = None;
        self.inbox_prs = list;
        if let Some(repo) = &self.selected_repo_filter
            && !self.inbox_prs.iter().any(|p| &p.repo == repo)
        {
            self.selected_repo_filter = None;
        }
        if let Some(author) = &self.selected_author_filter
            && !self
                .inbox_prs
                .iter()
                .any(|p| p.author.eq_ignore_ascii_case(author))
        {
            self.selected_author_filter = None;
        }
        if let Some(rev) = &self.selected_reviewer_filter
            && !self.inbox_prs.iter().any(|p| {
                p.requested_reviewers
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(rev))
            })
        {
            self.selected_reviewer_filter = None;
        }
        if self.selected_pr_key.is_none() && self.active_pr.is_none() && !self.inbox_prs.is_empty() {
            let first = self.inbox_prs[0].clone();
            self.select_pull_request(&first.repo, first.number, false);
        }
    }

    /// When refreshed details arrive for the PR already on screen, keep the
    /// review currently shown if it is newer than the stored one (e.g. adopted
    /// from the server while `gh` was still loading).
    fn prefer_current_review(
        &self,
        details: &GitHubPullRequestDetails,
        incoming: Option<GeneratedReview>,
    ) -> Option<GeneratedReview> {
        let same_pr = self
            .active_pr
            .as_ref()
            .is_some_and(|p| p.pr_key() == details.pr_key());
        let current = self.active_review.clone().filter(|_| same_pr);
        let chosen = match (current, incoming) {
            (Some(cur), Some(inc)) if cur.generated_at > inc.generated_at => Some(cur),
            (Some(cur), None) => Some(cur),
            (_, inc) => inc,
        };
        chosen.map(|mut r| {
            r.findings = reconcile_published_findings(&r.findings, &details.review_threads);
            r
        })
    }

    pub fn cloud_review_for_active_pr(&self) -> Option<&GeneratedReview> {
        let pr = self.active_pr.as_ref()?;
        let cloud = self.active_pr_remote_review.as_ref()?;
        if !cloud.reviewed_head_sha.is_empty()
            && !pr.head_sha.is_empty()
            && cloud.reviewed_head_sha != pr.head_sha
        {
            return None;
        }
        Some(cloud)
    }

    fn active_pr_normalized_key(&self) -> Option<String> {
        self.active_pr
            .as_ref()
            .map(|p| normalized_pr_key(&p.pr_key()))
            .or_else(|| self.selected_pr_key.as_deref().map(normalized_pr_key))
    }

    pub fn has_cloud_review(&self) -> bool {
        self.active_pr_remote_review.is_some()
            || matches!(
                self.active_pr_remote_status,
                RemoteReviewStatus::Ready | RemoteReviewStatus::Stale
            )
            || self
                .active_review
                .as_ref()
                .is_some_and(|r| r.source == Some(ReviewSource::Cloud))
    }

    /// True when the review currently displayed on screen came from the cloud
    /// pre-reviewer (triage) rather than a deep local review.
    pub fn is_active_review_pre_review(&self) -> bool {
        let Some(active) = &self.active_review else {
            return false;
        };
        match active.source {
            Some(ReviewSource::Cloud) => true,
            Some(ReviewSource::Local) => false,
            None => {
                if let Some(cloud) = &self.active_pr_remote_review {
                    active.generated_at == cloud.generated_at
                        && active.reviewed_head_sha == cloud.reviewed_head_sha
                        && active.model_label == cloud.model_label
                } else {
                    self.is_remote_configured()
                        && matches!(
                            self.active_pr_remote_status,
                            RemoteReviewStatus::Ready | RemoteReviewStatus::Stale
                        )
                }
            }
        }
    }

    pub fn has_local_review(&self) -> bool {
        if self.active_review.is_some() && !self.is_active_review_pre_review() {
            return true;
        }
        self.active_pr_normalized_key()
            .as_deref()
            .is_some_and(|k| self.local_reviewed_pr_keys.contains(k))
    }

    /// Default target for the primary toolbar Review button:
    /// - Neither ran or only Cloud pre-review ran -> Local (`Run Review`)
    /// - Cloud + Local and last review is Local -> Local (`Re-run Review`)
    /// - Cloud + Local and user explicitly re-ran Cloud last -> Cloud (`Re-run Pre-review`)
    pub fn default_review_source(&self) -> ReviewSource {
        if !self.is_remote_configured() {
            return ReviewSource::Local;
        }
        if self.has_local_review() && self.is_active_review_pre_review() {
            ReviewSource::Cloud
        } else {
            ReviewSource::Local
        }
    }

    /// Automatic Ask AI follow-up target (no manual Cloud/Local switch needed):
    /// uses a local Pi fork (with worktree + forked remote session when present)
    /// whenever local Pi is ready, falling back to the remote session otherwise.
    pub fn effective_follow_up_target(&self) -> FollowUpTarget {
        if !self.is_remote_configured() {
            return FollowUpTarget::LocalFork;
        }
        let local_pi_ready = self
            .agents
            .iter()
            .any(|a| a.id == CodeAgent::Pi && a.ready);
        if local_pi_ready {
            FollowUpTarget::LocalFork
        } else {
            FollowUpTarget::RemoteSession
        }
    }

    fn reset_active_remote_state(&mut self) {
        self.active_pr_remote_status = RemoteReviewStatus::None;
        self.active_pr_has_remote_session = false;
        self.active_pr_remote_review_error = None;
        self.active_pr_remote_review = None;
        self.active_follow_ups.clear();
        if let Some(flag) = self.follow_up_cancel_flag.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.follow_up_local_run = None;
        self.follow_up_sending = false;
        self.follow_up_streaming_id = None;
        self.follow_up_streaming_text.clear();
        self.follow_up_status = None;
    }

    /// Drops everything derived from the current remote session.
    fn clear_remote_session_state(&mut self) {
        self.remote_me = None;
        self.remote_inbox_by_key.clear();
        self.reset_active_remote_state();
    }

    fn save_settings_quietly(&mut self, context: &str) {
        if self.is_headless_scene {
            return;
        }
        match save_app_settings(&self.settings) {
            Ok(saved) => self.settings = saved,
            Err(err) => self.log_error(context, err),
        }
    }

    // -- Event stream -------------------------------------------------------

    /// (Re)connects the SSE stream when the remote server is configured.
    pub fn start_remote_sse(&mut self) {
        self.stop_remote_sse();
        let Some(client) = self.remote_client() else {
            return;
        };
        self.remote_sse_generation += 1;
        let generation = self.remote_sse_generation;
        let stop = Arc::new(AtomicBool::new(false));
        self.remote_sse_stop = Some(stop.clone());
        self.remote_sse_had_connection = false;
        self.remote_connection = RemoteConnectionState::Connecting;
        self.sync_remote_preferences();

        self.spawn_bg(move |tx, waker| {
            let status_tx = tx.clone();
            let status_waker = waker.clone();
            client.stream_events(
                &stop,
                |status| {
                    let _ = status_tx.send(BackgroundMsg::RemoteSseStatus { generation, status });
                    wake(&status_waker);
                },
                |event| {
                    let _ = tx.send(BackgroundMsg::RemoteSseEvent { generation, event });
                    wake(&waker);
                },
            );
        });
        self.spawn_remote_me();
    }

    pub fn stop_remote_sse(&mut self) {
        if let Some(stop) = self.remote_sse_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.remote_sse_generation += 1;
        self.remote_connection = RemoteConnectionState::Disconnected;
    }

    fn spawn_remote_me(&mut self) {
        let Some(client) = self.remote_client() else {
            return;
        };
        let generation = self.remote_sse_generation;
        self.spawn_bg(move |tx, waker| {
            let _ = tx.send(BackgroundMsg::RemoteMeLoaded {
                generation,
                result: client.fetch_me(),
            });
            wake(&waker);
        });
    }

    pub fn sync_remote_preferences(&mut self) {
        if self.is_headless_scene {
            return;
        }
        let Some(client) = self.remote_client() else {
            return;
        };
        let lang = self.settings.review_language;
        let instructions = self.active_instruction_content();
        self.spawn_bg(move |_tx, _waker| {
            let _ = client.update_preferences(lang, &instructions);
        });
    }

    fn spawn_remote_pr_bundle(&mut self, repo: &str, number: u64) {
        let Some(client) = self.remote_client() else {
            return;
        };
        let generation = self.remote_sse_generation;
        let repo = repo.to_string();
        self.spawn_bg(move |tx, waker| {
            let result = client.fetch_pr_bundle(&repo, number);
            let _ = tx.send(BackgroundMsg::RemotePrBundleLoaded {
                generation,
                repo,
                number,
                result,
            });
            wake(&waker);
        });
    }

    // -- Auth ---------------------------------------------------------------

    /// `GET /health` against the URL typed in settings (or the saved one).
    pub fn trigger_remote_health_check(&mut self) {
        if self.is_headless_scene {
            return;
        }
        let base_url = match self.remote_url_candidate() {
            Ok(url) => url,
            Err(err) => {
                self.remote_health = None;
                self.remote_auth_error = Some(err);
                return;
            }
        };
        let client = match RemoteClient::new(&base_url, None) {
            Ok(c) => c,
            Err(err) => {
                self.remote_auth_error = Some(err.to_string());
                return;
            }
        };
        self.remote_auth_error = None;
        self.spawn_bg(move |tx, waker| {
            let result = client.check_health().map_err(String::from);
            let _ = tx.send(BackgroundMsg::RemoteHealthChecked { base_url, result });
            wake(&waker);
        });
    }

    fn begin_remote_auth(&mut self, status: &str, tx: &mut Tx) -> Option<(u64, String, RemoteClient)> {
        if self.remote_auth_busy || self.is_headless_scene {
            return None;
        }
        let base_url = match self.remote_url_candidate() {
            Ok(url) => url,
            Err(err) => {
                self.remote_auth_error = Some(err.clone());
                self.push_toast(Tone::Error, "Invalid remote server URL", Some(err), tx);
                return None;
            }
        };
        let client = match RemoteClient::new(&base_url, None) {
            Ok(c) => c,
            Err(err) => {
                self.remote_auth_error = Some(err.to_string());
                return None;
            }
        };
        self.remote_auth_attempt += 1;
        self.remote_auth_busy = true;
        self.remote_auth_error = None;
        self.remote_auth_status = Some(status.to_string());
        Some((self.remote_auth_attempt, base_url, client))
    }

    /// Browser GitHub OAuth: opens `authorizeUrl` and polls until the server
    /// reports complete / error, or the user cancels (`cancel_remote_auth`).
    pub fn trigger_remote_oauth_login(&mut self, tx: &mut Tx) {
        let Some((attempt, base_url, client)) = self.begin_remote_auth("Starting GitHub sign-in…", tx)
        else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.remote_oauth_cancel = Some(cancel.clone());

        self.spawn_bg(move |tx, waker| {
            let finish = |result: Result<RemoteTokenLoginResponse, String>| {
                let _ = tx.send(BackgroundMsg::RemoteAuthCompleted {
                    attempt,
                    base_url: base_url.clone(),
                    result,
                });
                wake(&waker);
            };
            let init = match client.init_oauth_login() {
                Ok(init) => init,
                Err(err) => return finish(Err(err.to_string())),
            };
            let (Some(login_id), Some(authorize_url), true) =
                (init.login_id, init.authorize_url, init.oauth_configured)
            else {
                return finish(Err(
                    "GitHub OAuth is not configured on this server. Use \"Connect with GitHub CLI\" instead."
                        .to_string(),
                ));
            };
            let _ = tx.send(BackgroundMsg::RemoteOAuthStarted { attempt, authorize_url });
            wake(&waker);

            let started = std::time::Instant::now();
            let mut transient_failures = 0u32;
            loop {
                let wait_until = std::time::Instant::now() + OAUTH_POLL_INTERVAL;
                while std::time::Instant::now() < wait_until {
                    if cancel.load(Ordering::Relaxed) {
                        return finish(Err("Sign-in cancelled.".to_string()));
                    }
                    thread::sleep(std::time::Duration::from_millis(100));
                }
                if started.elapsed() > OAUTH_TIMEOUT {
                    return finish(Err("Timed out waiting for GitHub sign-in.".to_string()));
                }
                match client.poll_oauth_login(&login_id) {
                    Ok(poll) => {
                        transient_failures = 0;
                        match poll.status {
                            RemoteOAuthPollStatus::Pending => {}
                            RemoteOAuthPollStatus::Complete => {
                                return finish(match (poll.session_token, poll.github_login) {
                                    (Some(session_token), Some(github_login))
                                        if !session_token.trim().is_empty() =>
                                    {
                                        Ok(RemoteTokenLoginResponse {
                                            session_token,
                                            github_login,
                                        })
                                    }
                                    _ => Err("Server completed sign-in without a session.".to_string()),
                                });
                            }
                            RemoteOAuthPollStatus::Error => {
                                return finish(Err(poll
                                    .error
                                    .unwrap_or_else(|| "GitHub sign-in failed.".to_string())));
                            }
                        }
                    }
                    Err(RemoteError::Transport(_)) if transient_failures < 5 => {
                        transient_failures += 1;
                    }
                    Err(err) => return finish(Err(err.to_string())),
                }
            }
        });
    }

    /// Exchanges the local `gh auth token` for a server session
    /// (`POST /api/v1/auth/github-token`).
    pub fn trigger_remote_connect_with_gh(&mut self, tx: &mut Tx) {
        let Some((attempt, base_url, client)) =
            self.begin_remote_auth("Connecting with GitHub CLI token…", tx)
        else {
            return;
        };
        self.spawn_bg(move |tx, waker| {
            let result = get_local_gh_token()
                .and_then(|token| client.connect_with_gh_token(&token).map_err(String::from));
            let _ = tx.send(BackgroundMsg::RemoteAuthCompleted {
                attempt,
                base_url,
                result,
            });
            wake(&waker);
        });
    }

    /// 1-click automatic connection: uses browser OAuth when configured on the server, otherwise
    /// falls back seamlessly to the local GitHub CLI (`gh`) token.
    pub fn trigger_remote_auto_connect(&mut self, tx: &mut Tx) {
        let Some((attempt, base_url, client)) = self.begin_remote_auth("Signing in with GitHub…", tx)
        else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.remote_oauth_cancel = Some(cancel.clone());

        self.spawn_bg(move |tx, waker| {
            let finish = |result: Result<RemoteTokenLoginResponse, String>| {
                let _ = tx.send(BackgroundMsg::RemoteAuthCompleted {
                    attempt,
                    base_url: base_url.clone(),
                    result,
                });
                wake(&waker);
            };
            let init = match client.init_oauth_login() {
                Ok(init) => init,
                Err(err) => return finish(Err(err.to_string())),
            };
            if let (Some(login_id), Some(authorize_url), true) =
                (init.login_id, init.authorize_url, init.oauth_configured)
            {
                let _ = tx.send(BackgroundMsg::RemoteOAuthStarted {
                    attempt,
                    authorize_url,
                });
                wake(&waker);

                let started = std::time::Instant::now();
                let mut transient_failures = 0u32;
                loop {
                    let wait_until = std::time::Instant::now() + OAUTH_POLL_INTERVAL;
                    while std::time::Instant::now() < wait_until {
                        if cancel.load(Ordering::Relaxed) {
                            return finish(Err("Sign-in cancelled.".to_string()));
                        }
                        thread::sleep(std::time::Duration::from_millis(100));
                    }
                    if started.elapsed() > OAUTH_TIMEOUT {
                        return finish(Err("Timed out waiting for GitHub sign-in.".to_string()));
                    }
                    match client.poll_oauth_login(&login_id) {
                        Ok(poll) => {
                            transient_failures = 0;
                            match poll.status {
                                RemoteOAuthPollStatus::Pending => {}
                                RemoteOAuthPollStatus::Complete => {
                                    return finish(match (poll.session_token, poll.github_login) {
                                        (Some(session_token), Some(github_login))
                                            if !session_token.trim().is_empty() =>
                                        {
                                            Ok(RemoteTokenLoginResponse {
                                                session_token,
                                                github_login,
                                            })
                                        }
                                        _ => Err("Server completed sign-in without a session.".to_string()),
                                    });
                                }
                                RemoteOAuthPollStatus::Error => {
                                    return finish(Err(poll
                                        .error
                                        .unwrap_or_else(|| "GitHub sign-in failed.".to_string())));
                                }
                            }
                        }
                        Err(RemoteError::Transport(_)) if transient_failures < 5 => {
                            transient_failures += 1;
                        }
                        Err(err) => return finish(Err(err.to_string())),
                    }
                }
            } else {
                let result = get_local_gh_token()
                    .and_then(|token| client.connect_with_gh_token(&token).map_err(String::from))
                    .map_err(|err| {
                        format!(
                            "Sign in with GitHub CLI first (or enable browser OAuth on the server): {err}"
                        )
                    });
                finish(result);
            }
        });
    }

    /// Cancels a pending browser sign-in.
    pub fn cancel_remote_auth(&mut self) {
        if let Some(flag) = self.remote_oauth_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if self.remote_auth_busy {
            self.remote_auth_attempt += 1;
            self.remote_auth_busy = false;
            self.remote_auth_status = None;
        }
    }

    fn apply_remote_session(&mut self, base_url: String, login: RemoteTokenLoginResponse, tx: &mut Tx) {
        self.settings.remote_enabled = true;
        self.settings.remote_server_url = Some(base_url.clone());
        self.settings.remote_session_token = Some(login.session_token);
        self.settings.remote_github_login = Some(login.github_login.clone());
        self.save_settings_quietly("Save remote session");
        self.remote_server_url_edit = TextEdit::new(base_url);
        self.remote_auth_status = Some(format!("Connected as @{}", login.github_login));
        self.remote_auth_error = None;
        self.start_remote_sse();
        self.refresh_inbox();
        if let Some((repo, number)) = self.selected_pr_key.as_deref().and_then(split_pr_key) {
            self.spawn_remote_pr_bundle(&repo, number);
        }
        self.push_toast(
            Tone::Success,
            "Connected to remote reviewer",
            Some(format!("Signed in as @{}.", login.github_login)),
            tx,
        );
    }

    /// Forgets the server session and returns to local-only `gh` mode. The
    /// server URL is kept so reconnecting is one click.
    pub fn disconnect_remote(&mut self, tx: &mut Tx) {
        self.cancel_remote_auth();
        self.stop_remote_sse();
        self.clear_remote_session_state();
        self.settings.remote_session_token = None;
        self.settings.remote_github_login = None;
        self.save_settings_quietly("Disconnect remote server");
        self.remote_auth_status = None;
        self.remote_auth_error = None;
        self.push_toast(
            Tone::Info,
            "Disconnected from remote reviewer",
            Some("Using the local GitHub CLI inbox.".into()),
            tx,
        );
        self.refresh_inbox();
    }

    /// Opens the setup wizard from anywhere (e.g., Settings) at step 0.
    pub fn open_onboarding(&mut self) {
        self.onboarding_step = 0;
        self.screen = Screen::Onboarding;
    }

    /// Updates the onboarding workflow choice without firing redundant inbox refreshes.
    pub fn set_onboarding_remote_mode(&mut self, enabled: bool) {
        if self.settings.remote_enabled == enabled {
            return;
        }
        self.settings.remote_enabled = enabled;
        self.save_settings_quietly("Select onboarding mode");
        if !enabled {
            self.stop_remote_sse();
            self.clear_remote_session_state();
        }
    }

    /// Marks onboarding complete and transitions into the main workspace.
    pub fn finish_onboarding(&mut self) {
        self.settings.onboarding_complete = true;
        self.screen = Screen::Workspace;
        self.save_settings_quietly("Finish onboarding");
        if self.is_remote_configured() {
            if self.remote_sse_stop.is_none() {
                self.start_remote_sse();
            }
            self.refresh_inbox();
        }
    }

    /// Turns the remote integration on/off without discarding the session.
    pub fn set_remote_enabled(&mut self, enabled: bool) {
        if self.settings.remote_enabled == enabled {
            return;
        }
        self.settings.remote_enabled = enabled;
        self.save_settings_quietly("Toggle remote server");
        if self.is_remote_configured() {
            self.start_remote_sse();
        } else {
            self.stop_remote_sse();
            self.clear_remote_session_state();
        }
        self.refresh_inbox();
    }

    fn handle_remote_unauthorized(&mut self, tx: &mut Tx) {
        if self.settings.remote_session_token.is_none() {
            return;
        }
        self.stop_remote_sse();
        self.clear_remote_session_state();
        self.settings.remote_session_token = None;
        self.save_settings_quietly("Expire remote session");
        let msg = "Remote session expired. Sign in again.".to_string();
        self.remote_connection = RemoteConnectionState::Error(msg.clone());
        self.remote_auth_error = Some(msg);
        self.log_error("Remote server", "Session rejected with 401 Unauthorized.");
        self.push_toast(
            Tone::Warning,
            "Remote session expired",
            Some("Falling back to the local GitHub CLI. Reconnect in Settings.".into()),
            tx,
        );
    }

    fn report_remote_error(&mut self, context: &str, err: &RemoteError, tx: &mut Tx, toast: bool) {
        if err.is_unauthorized() {
            self.handle_remote_unauthorized(tx);
            return;
        }
        self.log_error(context, err.to_string());
        if toast {
            self.push_toast(Tone::Error, context.to_string(), Some(err.to_string()), tx);
        }
    }

    // -- Server actions -----------------------------------------------------

    /// `POST /api/v1/watcher/sync`
    pub fn trigger_remote_sync(&mut self, tx: &mut Tx) {
        let Some(client) = self.remote_client() else {
            self.push_toast(Tone::Warning, "Remote reviewer not connected", None, tx);
            return;
        };
        let generation = self.remote_sse_generation;
        self.spawn_bg(move |tx, waker| {
            let result = client.trigger_sync().map(|r| r.status);
            let _ = tx.send(BackgroundMsg::RemoteActionDone {
                generation,
                action: RemoteAction::Sync,
                result,
            });
            wake(&waker);
        });
    }

    /// `POST /api/v1/prs/{owner}/{repo}/{number}/re-review` for the selected PR.
    pub fn trigger_remote_rereview(&mut self, tx: &mut Tx) {
        let Some(client) = self.remote_client() else {
            self.push_toast(Tone::Warning, "Remote reviewer not connected", None, tx);
            return;
        };
        let Some(key) = self.selected_pr_key.clone() else {
            return;
        };
        let Some((repo, number)) = split_pr_key(&key) else {
            return;
        };
        self.active_pr_remote_status = RemoteReviewStatus::Queued;
        self.active_pr_remote_review_error = None;
        if self.review_generating_key.is_none() {
            self.review_transcript.clear();
        }
        if let Some(item) = self.remote_inbox_by_key.get_mut(&normalized_pr_key(&key)) {
            item.review_status = RemoteReviewStatus::Queued;
            item.review_error = None;
        }
        let generation = self.remote_sse_generation;
        let lang = self.settings.review_language;
        let instructions = self.active_instruction_content();
        self.spawn_bg(move |tx, waker| {
            let _ = client.update_preferences(lang, &instructions);
            let result = client.trigger_rereview(&repo, number).map(|r| r.status);
            let _ = tx.send(BackgroundMsg::RemoteActionDone {
                generation,
                action: RemoteAction::ReReview { key },
                result,
            });
            wake(&waker);
        });
    }

    // -- Follow-ups ---------------------------------------------------------

    fn upsert_follow_up(&mut self, msg: FollowUpMessage) {
        if let Some(existing) = self
            .active_follow_ups
            .iter_mut()
            .find(|m| m.id == msg.id && m.role == msg.role)
        {
            *existing = msg;
        } else {
            self.active_follow_ups.push(msg);
        }
    }

    /// Replaces the conversation with the server's copy while keeping local
    /// fork messages and optimistic prompts the server has not echoed yet.
    fn merge_server_follow_ups(&mut self, server: Vec<FollowUpMessage>) {
        let mut merged = server;
        for m in std::mem::take(&mut self.active_follow_ups) {
            let known = merged.iter().any(|s| {
                (s.id == m.id && s.role == m.role)
                    || (m.origin == FollowUpOrigin::Remote
                        && m.role == FollowUpRole::User
                        && s.role == FollowUpRole::User
                        && s.text == m.text)
            });
            let keep = m.origin == FollowUpOrigin::Local || m.id.starts_with("pending-");
            if !known && keep {
                merged.push(m);
            }
        }
        merged.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        self.active_follow_ups = merged;
    }

    /// Sends `follow_up_edit` to the selected target. While a remote answer is
    /// streaming, a new remote prompt is sent as `steer`.
    pub fn send_follow_up(&mut self, tx: &mut Tx) {
        let text = self.follow_up_edit.text.trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(key) = self.selected_pr_key.clone() else {
            return;
        };
        let Some((repo, number)) = split_pr_key(&key) else {
            return;
        };

        match self.effective_follow_up_target() {
            FollowUpTarget::RemoteSession => {
                let Some(client) = self.remote_client() else {
                    self.push_toast(
                        Tone::Warning,
                        "Remote reviewer not connected",
                        Some("Connect in Settings or switch the follow-up target to Local fork.".into()),
                        tx,
                    );
                    return;
                };
                let mode = match (self.follow_up_sending, self.follow_up_local_run.is_some()) {
                    (true, true) => {
                        self.push_toast(Tone::Info, "A local follow-up is still running", None, tx);
                        return;
                    }
                    (true, false) => FollowUpMode::Steer,
                    (false, _) => FollowUpMode::FollowUp,
                };
                self.follow_up_seq += 1;
                let pending_id = format!("pending-{}", self.follow_up_seq);
                self.active_follow_ups.push(FollowUpMessage {
                    id: pending_id.clone(),
                    role: FollowUpRole::User,
                    origin: FollowUpOrigin::Remote,
                    text: text.clone(),
                    created_at: now_iso_timestamp(),
                });
                self.follow_up_edit = TextEdit::new("");
                if mode == FollowUpMode::FollowUp {
                    self.follow_up_sending = true;
                    self.follow_up_streaming_id = None;
                    self.follow_up_streaming_text.clear();
                    self.follow_up_status = Some("Sending to remote session…".into());
                }
                self.spawn_bg(move |tx, waker| {
                    let result = client.send_follow_up(&repo, number, &text, mode);
                    let _ = tx.send(BackgroundMsg::FollowUpAccepted {
                        key,
                        pending_id,
                        text,
                        mode,
                        result,
                    });
                    wake(&waker);
                });
            }
            FollowUpTarget::LocalFork => {
                if self.follow_up_sending {
                    self.push_toast(Tone::Info, "A follow-up is already running", None, tx);
                    return;
                }
                if self.is_headless_scene {
                    return;
                }
                let Some(details) = self
                    .active_pr
                    .clone()
                    .filter(|p| pr_key_eq(Some(&p.pr_key()), Some(&key)))
                else {
                    self.push_toast(Tone::Info, "Pull request details are still loading", None, tx);
                    return;
                };
                self.follow_up_seq += 1;
                let run = self.follow_up_seq;
                let cancel = Arc::new(AtomicBool::new(false));
                self.follow_up_cancel_flag = Some(cancel.clone());
                self.follow_up_local_run = Some(run);
                self.follow_up_sending = true;
                self.follow_up_streaming_id = Some(format!("local-{run}"));
                self.follow_up_streaming_text.clear();
                self.follow_up_status = Some("Starting local follow-up…".into());
                self.active_follow_ups.push(FollowUpMessage {
                    id: format!("local-{run}"),
                    role: FollowUpRole::User,
                    origin: FollowUpOrigin::Local,
                    text: text.clone(),
                    created_at: now_iso_timestamp(),
                });
                self.follow_up_edit = TextEdit::new("");

                let client = self.remote_client();
                let settings = self.settings.clone();
                self.spawn_bg(move |tx, waker| {
                    let progress = |event: LocalFollowUpEvent| {
                        let _ = tx.send(BackgroundMsg::LocalFollowUpProgress {
                            run,
                            key: key.clone(),
                            event,
                        });
                        wake(&waker);
                    };
                    let mut session = None;
                    if let Some(client) = client {
                        progress(LocalFollowUpEvent::Status("Downloading remote review session…".into()));
                        match client.download_session_jsonl(&repo, number) {
                            Ok(path) => session = path,
                            Err(err) => progress(LocalFollowUpEvent::Status(format!(
                                "Remote session unavailable ({err}); continuing without it."
                            ))),
                        }
                    }
                    let result = run_local_followup_with_fork_cancellable(
                        &details,
                        &settings,
                        session.as_deref(),
                        &text,
                        Some(&cancel),
                        progress,
                    );
                    let _ = tx.send(BackgroundMsg::LocalFollowUpFinished { run, key, result });
                    wake(&waker);
                });
            }
        }
    }

    /// Stops waiting for the current follow-up. A local fork is killed; a
    /// remote answer keeps running on the server and still lands via SSE.
    pub fn cancel_follow_up(&mut self, tx: &mut Tx) {
        if let Some(flag) = self.follow_up_cancel_flag.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.follow_up_local_run = None;
        if self.follow_up_sending {
            self.follow_up_sending = false;
            self.follow_up_streaming_id = None;
            self.follow_up_streaming_text.clear();
            self.follow_up_status = None;
            self.push_toast(Tone::Info, "Follow-up cancelled", None, tx);
        }
    }

    // -- Background message handling ---------------------------------------

    fn apply_remote_bundle(&mut self, repo: &str, number: u64, bundle: RemotePrBundle) {
        let key = format!("{repo}#{number}");
        let norm_key = normalized_pr_key(&key);
        self.active_pr_remote_status = bundle.review_status;
        self.active_pr_has_remote_session = bundle.has_session;
        self.active_pr_remote_review_error = bundle.review_error.clone();
        if let Some(item) = self.remote_inbox_by_key.get_mut(&norm_key) {
            item.review_status = bundle.review_status;
            item.has_session = bundle.has_session;
            item.review_error = bundle.review_error.clone();
        }
        self.merge_server_follow_ups(bundle.follow_ups);

        if self.review_generating_key.is_none() && !bundle.transcript.is_empty() {
            let start = bundle.transcript.len().saturating_sub(MAX_TRANSCRIPT_ENTRIES);
            self.review_transcript = bundle.transcript[start..]
                .iter()
                .map(|e| e.to_transcript_entry())
                .collect();
        }

        let active_matches = self
            .active_pr
            .as_ref()
            .is_some_and(|p| pr_key_eq(Some(&p.pr_key()), Some(&key)));
        let details_valid = bundle.details.repo.eq_ignore_ascii_case(repo)
            && bundle.details.pull_request_number == number;
        let mut effective_discarded = if !self.is_headless_scene {
            let store = DiscardedFindingsStore::default();
            if !bundle.discarded_findings.is_empty() {
                let _ = store.merge_for_pr(repo, number, bundle.discarded_findings.clone());
            }
            store.get_for_pr(repo, number)
        } else if active_matches {
            self.active_pr_discarded_findings.clone()
        } else {
            Vec::new()
        };
        merge_discarded_findings(&mut effective_discarded, bundle.discarded_findings);
        if active_matches {
            self.active_pr_discarded_findings = effective_discarded.clone();
        }
        let threads = match &self.active_pr {
            Some(p) if active_matches => p.review_threads.clone(),
            _ => bundle.details.review_threads.clone(),
        };
        let remote_review = bundle.review.map(|mut r| {
            r.source = Some(ReviewSource::Cloud);
            r.findings = reconcile_published_findings(&r.findings, &threads);
            filter_discarded_findings(&mut r, &effective_discarded);
            r
        });
        self.active_pr_remote_review = remote_review.clone();
        let local_review = if active_matches {
            self.active_review.clone()
        } else if !self.is_headless_scene && details_valid {
            load_saved_review_for_pr(&bundle.details)
        } else {
            None
        };
        let (mut chosen, adopted) = merge_remote_review(local_review, remote_review);
        if let Some(ref mut rev) = chosen {
            filter_discarded_findings(rev, &effective_discarded);
        }

        if adopted
            && !self.is_headless_scene
            && let Some(review) = &chosen
        {
            let head_sha = if review.reviewed_head_sha.is_empty() {
                bundle.details.head_sha.as_str()
            } else {
                review.reviewed_head_sha.as_str()
            };
            if !head_sha.is_empty() {
                let _ = ReviewStore::default().save_generated_review(repo, number, head_sha, review);
            }
        }

        if active_matches {
            if adopted {
                self.set_active_review(chosen);
            }
        } else if details_valid {
            // Show server data instantly while the local `gh` load finishes.
            let mut details = bundle.details;
            details.body = rewrite_github_asset_urls(&details.body, repo, &details.head_ref_name);
            self.pr_loading = false;
            self.diff_loading = details.diff.is_empty() && details.changed_files_count != 0;
            self.pr_error = None;
            self.apply_loaded_pr(details, chosen);
        }
    }

    fn handle_remote_event(&mut self, event: RemoteServerEvent, tx: &mut Tx) -> bool {
        let key = event.pr_key();
        let norm_key = key.as_deref().map(normalized_pr_key);
        let is_selected = pr_key_eq(key.as_deref(), self.selected_pr_key.as_deref());
        match event {
            RemoteServerEvent::InboxUpdated => {
                self.spawn_inbox_fetch(true);
                false
            }
            RemoteServerEvent::PrStatus {
                review_status,
                head_sha,
                error,
                ..
            } => {
                if let Some(item) = norm_key
                    .as_ref()
                    .and_then(|k| self.remote_inbox_by_key.get_mut(k))
                {
                    item.review_status = review_status;
                    if let Some(sha) = &head_sha {
                        item.head_sha = sha.clone();
                    }
                    item.review_error = error.clone();
                }
                if is_selected {
                    if review_status == RemoteReviewStatus::Reviewing
                        && self.active_pr_remote_status != RemoteReviewStatus::Reviewing
                        && self.review_generating_key.is_none()
                    {
                        self.review_transcript.clear();
                    }
                    self.active_pr_remote_status = review_status;
                    self.active_pr_remote_review_error = error;
                }
                true
            }
            RemoteServerEvent::Transcript { entry, .. } => {
                if is_selected && self.review_generating_key.is_none() {
                    self.review_transcript.push(entry.to_transcript_entry());
                    if self.review_transcript.len() > MAX_TRANSCRIPT_ENTRIES {
                        let excess = self.review_transcript.len() - MAX_TRANSCRIPT_ENTRIES;
                        self.review_transcript.drain(..excess);
                    }
                    return true;
                }
                false
            }
            RemoteServerEvent::FollowUpDelta {
                follow_up_id,
                delta,
                ..
            } => {
                let remote_waiting = self.follow_up_sending && self.follow_up_local_run.is_none();
                if is_selected
                    && remote_waiting
                    && self
                        .follow_up_streaming_id
                        .as_deref()
                        .is_none_or(|id| id == follow_up_id)
                {
                    self.follow_up_streaming_id = Some(follow_up_id);
                    self.follow_up_streaming_text.push_str(&delta);
                    self.follow_up_status = None;
                    return true;
                }
                false
            }
            RemoteServerEvent::FollowUpDone {
                follow_up_id,
                message,
                ..
            } => {
                if !is_selected {
                    return false;
                }
                self.upsert_follow_up(message);
                if self.follow_up_local_run.is_none()
                    && (self.follow_up_streaming_id.as_deref() == Some(follow_up_id.as_str())
                        || self.follow_up_streaming_id.is_none())
                {
                    self.follow_up_sending = false;
                    self.follow_up_streaming_id = None;
                    self.follow_up_streaming_text.clear();
                    self.follow_up_status = None;
                }
                true
            }
            RemoteServerEvent::ReviewReady { head_sha, .. } => {
                if let Some(item) = norm_key
                    .as_ref()
                    .and_then(|k| self.remote_inbox_by_key.get_mut(k))
                {
                    item.review_status = RemoteReviewStatus::Ready;
                    item.review_error = None;
                    if let Some(sha) = &head_sha {
                        item.head_sha = sha.clone();
                        item.last_reviewed_sha = Some(sha.clone());
                    }
                }
                if is_selected && let Some((repo, number)) = key.as_deref().and_then(split_pr_key) {
                    self.active_pr_remote_status = RemoteReviewStatus::Ready;
                    self.active_pr_remote_review_error = None;
                    if self.review_generating_key.is_none() {
                        self.activity_drawer_open = false;
                    }
                    self.spawn_remote_pr_bundle(&repo, number);
                    self.push_toast(
                        Tone::Success,
                        "AI review ready",
                        Some(format!("Remote pre-review finished for {repo}#{number}.")),
                        tx,
                    );
                }
                true
            }
            RemoteServerEvent::ReviewFailed { error, .. } => {
                if let Some(item) = norm_key
                    .as_ref()
                    .and_then(|k| self.remote_inbox_by_key.get_mut(k))
                {
                    item.review_status = RemoteReviewStatus::Failed;
                    item.review_error = error.clone();
                }
                if is_selected {
                    self.active_pr_remote_status = RemoteReviewStatus::Failed;
                    self.active_pr_remote_review_error = error.clone();
                    if let Some(k) = &key {
                        self.log_error(
                            format!("Remote review for {k}"),
                            error.unwrap_or_else(|| "Remote review failed.".into()),
                        );
                    }
                }
                true
            }
        }
    }

    /// Handles every remote / follow-up `BackgroundMsg`. Returns whether the UI changed.
    fn handle_remote_msg(&mut self, msg: BackgroundMsg, tx: &mut Tx) -> bool {
        match msg {
            BackgroundMsg::RemoteHealthChecked { base_url, result } => {
                if self.remote_url_candidate().ok().as_deref() != Some(base_url.as_str()) {
                    return false;
                }
                match result {
                    Ok(health) => {
                        self.remote_health = Some(health);
                        self.remote_auth_error = None;
                    }
                    Err(err) => {
                        self.remote_health = None;
                        self.remote_auth_error = Some(err);
                    }
                }
            }
            BackgroundMsg::RemoteOAuthStarted {
                attempt,
                authorize_url,
            } => {
                if attempt != self.remote_auth_attempt || !self.remote_auth_busy {
                    return false;
                }
                match tx.open_url(&authorize_url) {
                    Ok(()) => {
                        self.remote_auth_status =
                            Some("Finish signing in with GitHub in your browser…".into());
                    }
                    Err(err) => {
                        self.remote_auth_status =
                            Some(format!("Open this URL to sign in: {authorize_url}"));
                        self.remote_auth_error = Some(format!("Could not open the browser: {err}"));
                    }
                }
            }
            BackgroundMsg::RemoteAuthCompleted {
                attempt,
                base_url,
                result,
            } => {
                if attempt != self.remote_auth_attempt {
                    return false;
                }
                self.remote_auth_busy = false;
                self.remote_oauth_cancel = None;
                match result {
                    Ok(login) => self.apply_remote_session(base_url, login, tx),
                    Err(err) => {
                        if is_access_pending_message(&err) {
                            self.remote_auth_status = Some(err.clone());
                            self.remote_auth_error = None;
                            self.push_toast(Tone::Info, "Access requested", Some(err), tx);
                        } else {
                            self.remote_auth_status = None;
                            self.remote_auth_error = Some(err.clone());
                            self.log_error("Remote sign-in", &err);
                            self.push_toast(Tone::Error, "Remote sign-in failed", Some(err), tx);
                        }
                    }
                }
            }
            BackgroundMsg::RemoteMeLoaded { generation, result } => {
                if generation != self.remote_sse_generation {
                    return false;
                }
                match result {
                    Ok(me) => self.remote_me = Some(me),
                    Err(err) => self.report_remote_error("Remote profile", &err, tx, false),
                }
            }
            BackgroundMsg::RemoteSseStatus { generation, status } => {
                if generation != self.remote_sse_generation {
                    return false;
                }
                match status {
                    RemoteStreamStatus::Connecting => {
                        if !matches!(self.remote_connection, RemoteConnectionState::Error(_)) {
                            self.remote_connection = RemoteConnectionState::Connecting;
                        }
                    }
                    RemoteStreamStatus::Connected => {
                        self.remote_connection = RemoteConnectionState::Connected;
                        if self.remote_sse_had_connection {
                            // Catch up on anything missed while disconnected.
                            self.spawn_inbox_fetch(true);
                            if let Some((repo, number)) =
                                self.selected_pr_key.as_deref().and_then(split_pr_key)
                            {
                                self.spawn_remote_pr_bundle(&repo, number);
                            }
                        }
                        self.remote_sse_had_connection = true;
                    }
                    RemoteStreamStatus::Reconnecting { error, retry_in } => {
                        self.remote_connection = RemoteConnectionState::Error(format!(
                            "{error} (retrying in {}s)",
                            retry_in.as_secs().max(1)
                        ));
                    }
                    RemoteStreamStatus::Unauthorized => self.handle_remote_unauthorized(tx),
                }
            }
            BackgroundMsg::RemoteSseEvent { generation, event } => {
                if generation != self.remote_sse_generation {
                    return false;
                }
                return self.handle_remote_event(event, tx);
            }
            BackgroundMsg::RemoteInboxLoaded {
                generation,
                quiet,
                result,
            } => {
                if generation != self.remote_sse_generation {
                    self.inbox_fetch_in_flight = false;
                    return false;
                }
                match result {
                    Ok(items) => {
                        self.inbox_fetch_in_flight = false;
                        let list: Vec<GitHubPullRequestSummary> =
                            items.iter().map(|i| i.summary.clone()).collect();
                        self.remote_inbox_by_key = items
                            .into_iter()
                            .map(|i| (normalized_pr_key(&i.key()), i))
                            .collect();
                        self.inbox_loading = false;
                        self.apply_inbox_list(list);
                    }
                    Err(err) => {
                        if quiet {
                            self.inbox_fetch_in_flight = false;
                            if err.is_unauthorized() {
                                self.handle_remote_unauthorized(tx);
                            }
                            // Transient 5xx/network hiccups during quiet background polls
                            // should not spam the Session Error Log; the SSE status pill
                            // already reflects connection health and the next tick retries.
                        } else {
                            // The local `gh` fallback result follows as `InboxLoaded`,
                            // which clears `inbox_fetch_in_flight`.
                            self.remote_inbox_by_key.clear();
                            self.report_remote_error("Remote inbox", &err, tx, false);
                        }
                    }
                }
            }
            BackgroundMsg::RemotePrBundleLoaded {
                generation,
                repo,
                number,
                result,
            } => {
                if generation != self.remote_sse_generation {
                    return false;
                }
                let target_key = format!("{repo}#{number}");
                if !pr_key_eq(self.selected_pr_key.as_deref(), Some(&target_key)) {
                    return false;
                }
                match result {
                    Ok(bundle) => self.apply_remote_bundle(&repo, number, bundle),
                    Err(err) if err.is_not_found() => {
                        self.active_pr_remote_status = RemoteReviewStatus::None;
                        self.active_pr_has_remote_session = false;
                    }
                    Err(err) => {
                        self.report_remote_error(&format!("Remote PR {repo}#{number}"), &err, tx, false)
                    }
                }
            }
            BackgroundMsg::RemoteActionDone {
                generation,
                action,
                result,
            } => {
                if generation != self.remote_sse_generation {
                    return false;
                }
                match (action, result) {
                    (RemoteAction::Sync, Ok(_)) => {
                        self.push_toast(Tone::Info, "Remote inbox sync started", None, tx);
                    }
                    (RemoteAction::ReReview { key }, Ok(_)) => {
                        self.push_toast(Tone::Info, "Remote re-review queued", Some(key), tx);
                    }
                    (RemoteAction::Sync, Err(err)) => {
                        self.report_remote_error("Remote sync failed", &err, tx, true);
                    }
                    (RemoteAction::ReReview { key }, Err(err)) => {
                        if pr_key_eq(self.selected_pr_key.as_deref(), Some(&key))
                            && self.active_pr_remote_status == RemoteReviewStatus::Queued
                        {
                            self.active_pr_remote_status = RemoteReviewStatus::None;
                        }
                        self.report_remote_error("Remote re-review failed", &err, tx, true);
                    }
                }
            }
            BackgroundMsg::FollowUpAccepted {
                key,
                pending_id,
                text,
                mode,
                result,
            } => {
                let is_selected = pr_key_eq(self.selected_pr_key.as_deref(), Some(&key));
                match result {
                    Ok(resp) => {
                        if !is_selected {
                            return false;
                        }
                        let already_known = self
                            .active_follow_ups
                            .iter()
                            .any(|m| m.id == resp.follow_up_id && m.role == FollowUpRole::User);
                        if let Some(pending) =
                            self.active_follow_ups.iter_mut().find(|m| m.id == pending_id)
                            && !already_known
                        {
                            pending.id = resp.follow_up_id.clone();
                        }
                        if mode == FollowUpMode::FollowUp
                            && self.follow_up_sending
                            && self.follow_up_streaming_id.is_none()
                        {
                            self.follow_up_streaming_id = Some(resp.follow_up_id);
                            self.follow_up_status = Some("Remote reviewer is thinking…".into());
                        }
                    }
                    Err(err) => {
                        if is_selected {
                            self.active_follow_ups.retain(|m| m.id != pending_id);
                            if mode == FollowUpMode::FollowUp && self.follow_up_local_run.is_none() {
                                self.follow_up_sending = false;
                                self.follow_up_streaming_id = None;
                                self.follow_up_streaming_text.clear();
                                self.follow_up_status = None;
                            }
                            if self.follow_up_edit.text.trim().is_empty() {
                                self.follow_up_edit = TextEdit::new(text);
                            }
                        }
                        self.report_remote_error("Follow-up failed", &err, tx, true);
                    }
                }
            }
            BackgroundMsg::LocalFollowUpProgress { run, key, event } => {
                if self.follow_up_local_run != Some(run)
                    || !pr_key_eq(self.selected_pr_key.as_deref(), Some(&key))
                {
                    return false;
                }
                match event {
                    LocalFollowUpEvent::TextDelta(delta) => {
                        self.follow_up_streaming_text.push_str(&delta);
                        self.follow_up_status = None;
                    }
                    LocalFollowUpEvent::Status(status) => self.follow_up_status = Some(status),
                    LocalFollowUpEvent::ToolUse(entry) => self.follow_up_status = Some(entry.text),
                }
            }
            BackgroundMsg::LocalFollowUpFinished { run, key, result } => {
                if self.follow_up_local_run != Some(run) {
                    return false;
                }
                self.follow_up_local_run = None;
                self.follow_up_cancel_flag = None;
                self.follow_up_sending = false;
                self.follow_up_streaming_id = None;
                self.follow_up_streaming_text.clear();
                self.follow_up_status = None;
                match result {
                    Ok(text) => {
                        if pr_key_eq(self.selected_pr_key.as_deref(), Some(&key)) {
                            self.upsert_follow_up(FollowUpMessage {
                                id: format!("local-{run}"),
                                role: FollowUpRole::Assistant,
                                origin: FollowUpOrigin::Local,
                                text,
                                created_at: now_iso_timestamp(),
                            });
                        }
                    }
                    Err(err) => {
                        self.log_error(format!("Local follow-up on {key}"), &err);
                        self.push_toast(Tone::Error, "Local follow-up failed", Some(err), tx);
                    }
                }
            }
            // Non-remote messages are handled in `drain_background`.
            _ => return false,
        }
        true
    }
}

pub fn load_saved_review_for_pr(details: &GitHubPullRequestDetails) -> Option<GeneratedReview> {
    let store = ReviewStore::default();
    let discarded =
        DiscardedFindingsStore::default().get_for_pr(&details.repo, details.pull_request_number);
    store
        .get_saved_review(&details.repo, details.pull_request_number, &details.head_sha)
        .or_else(|| store.get_latest_review_for_pr(&details.repo, details.pull_request_number))
        .map(|mut r| {
            r.findings = reconcile_published_findings(&r.findings, &details.review_threads);
            filter_discarded_findings(&mut r, &discarded);
            r
        })
}

pub fn paths_match(a: &str, b: &str) -> bool {
    let ca = a.trim().trim_start_matches("./").trim_start_matches('/');
    let cb = b.trim().trim_start_matches("./").trim_start_matches('/');
    if ca == cb {
        return true;
    }
    (ca.len() > cb.len() && ca.ends_with(cb) && ca.as_bytes()[ca.len() - cb.len() - 1] == b'/')
        || (cb.len() > ca.len()
            && cb.ends_with(ca)
            && cb.as_bytes()[cb.len() - ca.len() - 1] == b'/')
}

pub fn find_file_index(files: &[FileDiff], path: &str) -> Option<usize> {
    files.iter().position(|f| {
        paths_match(f.path(), path)
            || f.old_path.as_deref().is_some_and(|old| paths_match(old, path))
    })
}

pub fn resolve_diff_line(file_diff: &FileDiff, target_line: u32) -> Option<LineRef> {
    let mut closest_new: Option<(u32, u32)> = None;
    let mut first_available: Option<LineRef> = None;

    for hunk in &file_diff.hunks {
        for line in &hunk.lines {
            if let Some(n) = line.new {
                if first_available.is_none() {
                    first_available = Some(LineRef::new(Side::New, n));
                }
                if n == target_line {
                    return Some(LineRef::new(Side::New, n));
                }
                let dist = n.abs_diff(target_line);
                if closest_new.is_none_or(|(best_dist, _)| dist < best_dist) {
                    closest_new = Some((dist, n));
                }
            } else if let Some(o) = line.old {
                if first_available.is_none() {
                    first_available = Some(LineRef::new(Side::Old, o));
                }
                if o == target_line {
                    return Some(LineRef::new(Side::Old, o));
                }
            }
        }
    }

    if let Some((_, best_n)) = closest_new {
        return Some(LineRef::new(Side::New, best_n));
    }
    first_available
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_finding(id: &str, body: &str) -> ReviewFinding {
        ReviewFinding {
            id: id.into(),
            severity: ReviewSeverity::Medium,
            confidence: 0.9,
            title: "Test finding".into(),
            file_path: "src/lib.rs".into(),
            line_start: Some(12),
            line_end: Some(12),
            code_snippet: None,
            body: "Detailed body".into(),
            suggested_comment_body: Some(body.into()),
            fix_suggestion: None,
            publication: None,
        }
    }

    #[test]
    fn default_state_starts_clean_without_demo_pr() {
        let state = AppState::default();
        assert!(!state.is_headless_scene);
        assert_eq!(state.active_tab, WorkspaceTab::Overview);
        assert_eq!(state.inspector_tab, InspectorTab::Reviewers);
        assert!(state.active_pr.is_none());
        assert!(state.selected_pr_key.is_none());
        assert!(state.inbox_error.is_none());
        assert!(state.pr_error.is_none());
    }

    #[test]
    fn discard_and_edit_finding_updates_review() {
        let mut state = AppState::default();
        state.is_headless_scene = true;
        state.active_pr = Some(GitHubPullRequestDetails {
            repo: "owner/repo".into(),
            pull_request_number: 42,
            title: "Test".into(),
            author: "alice".into(),
            url: "https://github.com/owner/repo/pull/42".into(),
            body: String::new(),
            state: "OPEN".into(),
            is_draft: false,
            head_sha: "abc".into(),
            head_ref_name: "feat".into(),
            base_ref_name: "main".into(),
            changed_files_count: 1,
            additions: 1,
            deletions: 0,
            review_decision: None,
            reviews: vec![],
            review_requests: vec![],
            review_threads: vec![],
            comments: vec![],
            files: vec![],
            diff: String::new(),
            diff_error: None,
        });
        state.set_active_review(Some(GeneratedReview {
            summary: "Summary".into(),
            publishable_body: "Body".into(),
            verdict_recommendation: VerdictRecommendation::Comment,
            severity: ReviewSeverity::Medium,
            findings: vec![make_finding("f1", "Old draft"), make_finding("f2", "Keep me")],
            inline_comments: vec![],
            raw_output: String::new(),
            model_label: "Pi".into(),
            generated_at: "2026-01-01T00:00:00Z".into(),
            reviewed_head_sha: "abc".into(),
            diff_was_truncated: false,
            context_mode: None,
            source: None,
        }));
        state.review_finding_edit = Some(("f1".into(), TextEdit::new("Edited comment")));
        assert!(state
            .save_finding_comment_by_id("f1", "  Updated draft  ".into())
            .is_ok());
        assert!(state.review_finding_edit.is_none());
        assert_eq!(
            state.active_review.as_ref().unwrap().findings[0]
                .suggested_comment_body
                .as_deref(),
            Some("Updated draft")
        );

        assert!(state.save_finding_comment_by_id("f1", "   ".into()).is_err());

        state.inline_composer = Some(InlineComposerTarget::EditFinding {
            finding_id: "f1".into(),
        });
        assert!(state.discard_finding_by_id("f1"));
        assert!(state.inline_composer.is_none());
        let findings = &state.active_review.as_ref().unwrap().findings;
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].id, "f2");
    }

    #[test]
    fn settings_dirty_tracks_export_dir_and_syncs_instruction() {
        let mut state = AppState::default();
        state.settings.review_export_directory = Some("/tmp/reviews".into());
        state.discard_settings_edits();
        assert!(!state.is_settings_dirty());

        state.settings_export_dir_edit = TextEdit::new("/tmp/other");
        assert!(state.is_settings_dirty());

        state.discard_settings_edits();
        assert!(!state.is_settings_dirty());

        state.settings.custom_instructions = vec![
            crate::model::CustomInstruction {
                id: "one".into(),
                name: "One".into(),
                content: "Focus on tests".into(),
            },
            crate::model::CustomInstruction {
                id: "two".into(),
                name: "Two".into(),
                content: "Focus on SQL".into(),
            },
        ];
        state.selected_instruction_id = Some("missing".into());
        state.sync_selected_instruction();
        assert_eq!(state.selected_instruction_id.as_deref(), Some("one"));
        assert_eq!(state.active_instruction_content(), "Focus on tests");
        state.select_instruction("two".into());
        assert_eq!(state.selected_instruction_id.as_deref(), Some("two"));
        assert_eq!(state.active_instruction_content(), "Focus on SQL");
    }

    #[test]
    fn paths_match_handles_relative_and_prefixed_paths_without_false_positives() {
        assert!(paths_match("src/lib.rs", "./src/lib.rs"));
        assert!(paths_match("/a/b/src/lib.rs", "src/lib.rs"));
        assert!(paths_match("src/lib.rs", "crates/foo/src/lib.rs"));
        assert!(!paths_match("mysrc/lib.rs", "src/lib.rs"));
        assert!(!paths_match("src/lib.rs", "lib.rs2"));
        assert!(paths_match("", ""));
    }

    #[test]
    fn drain_background_returns_true_only_on_non_stale_updates() {
        let mut state = AppState {
            selected_pr_key: Some("org/repo#2".into()),
            ..Default::default()
        };
        let mut tx = Tx::default();

        // Stale message for #1 must not report a change
        let _ = state.bg_tx.send(BackgroundMsg::PrDetailsLoaded {
            repo: "org/repo".into(),
            number: 1,
            result: Err("stale".into()),
            saved_review: None,
            expect_diff: false,
        });
        assert!(!state.drain_background(&mut tx));

        // Fresh message for #2 must report changed = true so poll() triggers redraw
        let _ = state.bg_tx.send(BackgroundMsg::PrDiffLoaded {
            repo: "org/repo".into(),
            number: 2,
            diff: String::new(),
            diff_error: None,
        });
        assert!(state.drain_background(&mut tx));
    }

    fn make_review(generated_at: &str, findings: Vec<ReviewFinding>) -> GeneratedReview {
        GeneratedReview {
            summary: "Summary".into(),
            publishable_body: "Body".into(),
            verdict_recommendation: VerdictRecommendation::Comment,
            severity: ReviewSeverity::Medium,
            findings,
            inline_comments: vec![],
            raw_output: String::new(),
            model_label: "pi".into(),
            generated_at: generated_at.into(),
            reviewed_head_sha: "abc123".into(),
            diff_was_truncated: false,
            context_mode: None,
            source: None,
        }
    }

    #[test]
    fn merge_remote_review_prefers_newer_and_carries_publication() {
        let mut published = make_finding("f1", "body");
        published.publication = Some(ReviewFindingPublication {
            state: "published".into(),
            published_at: None,
            comment_url: Some("https://github.com/o/r/pull/1#c1".into()),
        });
        let local = make_review("2026-11-24T10:00:00Z", vec![published]);
        let remote = make_review(
            "2026-11-24T11:00:00Z",
            vec![make_finding("f1", "body"), make_finding("f2", "new")],
        );

        let (chosen, adopted) = merge_remote_review(Some(local.clone()), Some(remote.clone()));
        let chosen = chosen.unwrap();
        assert!(adopted);
        assert_eq!(chosen.generated_at, "2026-11-24T11:00:00Z");
        assert!(chosen.findings[0].is_published());
        assert!(!chosen.findings[1].is_published());

        // Local wins ties and newer local reviews (preserves user edits).
        let (kept, adopted) = merge_remote_review(Some(remote.clone()), Some(remote.clone()));
        assert!(!adopted);
        assert_eq!(kept.unwrap().findings.len(), 2);
        let (kept, adopted) = merge_remote_review(Some(remote.clone()), Some(local));
        assert!(!adopted);
        assert_eq!(kept.unwrap().generated_at, "2026-11-24T11:00:00Z");

        assert_eq!(merge_remote_review(None, None), (None, false));
        assert!(merge_remote_review(None, Some(remote)).1);
    }

    #[test]
    fn split_pr_key_parses_repo_and_number() {
        assert_eq!(split_pr_key("o/r#12"), Some(("o/r".to_string(), 12)));
        assert_eq!(split_pr_key("o/r#0"), None);
        assert_eq!(split_pr_key("o/r"), None);
        assert_eq!(split_pr_key("#3"), None);
    }

    #[test]
    fn effective_remote_server_url_defaults_and_respects_saved_override() {
        let mut state = AppState {
            is_headless_scene: true,
            ..Default::default()
        };
        assert_eq!(state.effective_remote_server_url(), DEFAULT_REMOTE_SERVER_URL);
        state.settings.remote_server_url = Some("https://custom.example.com".into());
        assert_eq!(state.effective_remote_server_url(), "https://custom.example.com");
    }

    #[test]
    fn remote_configuration_requires_enabled_and_token() {
        let mut state = AppState {
            is_headless_scene: true,
            ..Default::default()
        };
        state.settings.remote_enabled = true;
        state.settings.remote_server_url = None;
        state.settings.remote_session_token = None;
        assert!(!state.is_remote_configured());
        state.settings.remote_session_token = Some("tok".into());
        assert!(state.is_remote_configured());
        // Headless scenes never talk to the network.
        assert!(state.remote_client().is_none());
        state.settings.remote_enabled = false;
        assert!(!state.is_remote_configured());
    }

    #[test]
    fn switching_agent_clears_model_filters() {
        let mut state = AppState {
            is_headless_scene: true,
            settings_model_filter_edit: TextEdit::new("claude"),
            settings_model_provider_filter: Some("anthropic".into()),
            ..Default::default()
        };
        state.select_code_agent(CodeAgent::Codex);
        assert!(state.settings_model_filter_edit.text.is_empty());
        assert!(state.settings_model_provider_filter.is_none());
    }

    #[test]
    fn pending_access_auth_result_sets_info_status_without_error() {
        let msg = "Access requested for @octocat. Waiting for admin approval.";
        assert!(is_access_pending_message(msg));
        assert!(!is_access_pending_message("GitHub rejected the token."));

        let mut st = AppState {
            is_headless_scene: true,
            remote_auth_error: Some("stale error".into()),
            ..Default::default()
        };
        if is_access_pending_message(msg) {
            st.remote_auth_status = Some(msg.to_string());
            st.remote_auth_error = None;
        }
        assert_eq!(st.remote_auth_status.as_deref(), Some(msg));
        assert_eq!(st.remote_auth_error, None);
    }

    #[test]
    fn remote_sse_events_update_active_pr_and_follow_ups() {
        let mut state = AppState {
            is_headless_scene: true,
            selected_pr_key: Some("o/r#1".into()),
            remote_sse_generation: 5,
            ..Default::default()
        };
        state.remote_inbox_by_key.insert(
            "o/r#1".into(),
            RemoteInboxItem {
                summary: GitHubPullRequestSummary {
                    repo: "o/r".into(),
                    number: 1,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let mut tx = Tx::default();
        let send = |state: &AppState, generation: u64, event: RemoteServerEvent| {
            let _ = state
                .bg_tx
                .send(BackgroundMsg::RemoteSseEvent { generation, event });
        };

        // Events from a stale stream generation are dropped.
        send(
            &state,
            4,
            RemoteServerEvent::PrStatus {
                repo: "o/r".into(),
                number: 1,
                review_status: RemoteReviewStatus::Reviewing,
                head_sha: None,
                error: None,
            },
        );
        assert!(!state.drain_background(&mut tx));
        assert_eq!(state.active_pr_remote_status, RemoteReviewStatus::None);

        send(
            &state,
            5,
            RemoteServerEvent::PrStatus {
                repo: "o/r".into(),
                number: 1,
                review_status: RemoteReviewStatus::Reviewing,
                head_sha: Some("def".into()),
                error: None,
            },
        );
        send(
            &state,
            5,
            RemoteServerEvent::Transcript {
                repo: "o/r".into(),
                number: 1,
                entry: crate::model::RemoteTranscriptEntry {
                    kind: "status".into(),
                    text: "Reviewing diff".into(),
                    ..Default::default()
                },
            },
        );
        assert!(state.drain_background(&mut tx));
        assert_eq!(state.active_pr_remote_status, RemoteReviewStatus::Reviewing);
        assert_eq!(state.remote_inbox_by_key["o/r#1"].head_sha, "def");
        assert_eq!(state.review_transcript.last().unwrap().text, "Reviewing diff");

        // Streaming deltas only render while a remote follow-up is pending.
        send(
            &state,
            5,
            RemoteServerEvent::FollowUpDelta {
                repo: "o/r".into(),
                number: 1,
                follow_up_id: "fu-1".into(),
                delta: "ignored".into(),
            },
        );
        assert!(!state.drain_background(&mut tx));
        assert!(state.follow_up_streaming_text.is_empty());

        state.follow_up_sending = true;
        for delta in ["Hel", "lo"] {
            send(
                &state,
                5,
                RemoteServerEvent::FollowUpDelta {
                    repo: "o/r".into(),
                    number: 1,
                    follow_up_id: "fu-1".into(),
                    delta: delta.into(),
                },
            );
        }
        assert!(state.drain_background(&mut tx));
        assert_eq!(state.follow_up_streaming_id.as_deref(), Some("fu-1"));
        assert_eq!(state.follow_up_streaming_text, "Hello");

        send(
            &state,
            5,
            RemoteServerEvent::FollowUpDone {
                repo: "o/r".into(),
                number: 1,
                follow_up_id: "fu-1".into(),
                message: FollowUpMessage {
                    id: "fu-1".into(),
                    role: FollowUpRole::Assistant,
                    origin: FollowUpOrigin::Remote,
                    text: "Hello".into(),
                    created_at: "2026-11-24T12:00:00Z".into(),
                },
            },
        );
        send(
            &state,
            5,
            RemoteServerEvent::ReviewFailed {
                repo: "o/r".into(),
                number: 1,
                error: Some("pi crashed".into()),
            },
        );
        assert!(state.drain_background(&mut tx));
        assert!(!state.follow_up_sending);
        assert!(state.follow_up_streaming_text.is_empty());
        assert_eq!(state.active_follow_ups.len(), 1);
        assert_eq!(state.active_pr_remote_status, RemoteReviewStatus::Failed);
        assert_eq!(state.active_pr_remote_review_error.as_deref(), Some("pi crashed"));
        assert_eq!(
            state.remote_inbox_by_key["o/r#1"].review_status,
            RemoteReviewStatus::Failed
        );
    }

    #[test]
    fn remote_bundle_shows_details_instantly_and_merges_follow_ups() {
        let mut state = AppState {
            is_headless_scene: true,
            selected_pr_key: Some("o/r#7".into()),
            ..Default::default()
        };
        state.active_follow_ups = vec![
            FollowUpMessage {
                id: "pending-1".into(),
                role: FollowUpRole::User,
                origin: FollowUpOrigin::Remote,
                text: "Check queue.rs".into(),
                created_at: "2026-11-24T12:09:00Z".into(),
            },
            FollowUpMessage {
                id: "local-2".into(),
                role: FollowUpRole::Assistant,
                origin: FollowUpOrigin::Local,
                text: "Local answer".into(),
                created_at: "2026-11-24T12:20:00Z".into(),
            },
        ];
        let bundle = RemotePrBundle {
            details: GitHubPullRequestDetails {
                repo: "o/r".into(),
                pull_request_number: 7,
                title: "Queue fix".into(),
                author: "octocat".into(),
                head_sha: "abc123".into(),
                ..Default::default()
            },
            review_status: RemoteReviewStatus::Ready,
            last_reviewed_sha: Some("abc123".into()),
            review_error: None,
            review: Some(make_review("2026-11-24T12:05:00Z", vec![make_finding("f1", "x")])),
            transcript: vec![crate::model::RemoteTranscriptEntry {
                kind: "summary".into(),
                text: "Done".into(),
                ..Default::default()
            }],
            follow_ups: vec![FollowUpMessage {
                id: "fu-1".into(),
                role: FollowUpRole::User,
                origin: FollowUpOrigin::Remote,
                text: "Check queue.rs".into(),
                created_at: "2026-11-24T12:10:00Z".into(),
            }],
            has_session: true,
            discarded_findings: vec![],
        };
        let _ = state.bg_tx.send(BackgroundMsg::RemotePrBundleLoaded {
            generation: state.remote_sse_generation,
            repo: "o/r".into(),
            number: 7,
            result: Ok(bundle),
        });
        let mut tx = Tx::default();
        assert!(state.drain_background(&mut tx));

        assert_eq!(state.active_pr.as_ref().map(|p| p.pr_key()).as_deref(), Some("o/r#7"));
        assert_eq!(state.active_review.as_ref().map(|r| r.findings.len()), Some(1));
        assert!(state.active_pr_has_remote_session);
        assert_eq!(state.active_pr_remote_status, RemoteReviewStatus::Ready);
        assert_eq!(state.review_transcript.len(), 1);
        // Optimistic prompt deduped against the server copy; local answer kept.
        let ids: Vec<&str> = state.active_follow_ups.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["fu-1", "local-2"]);
    }

    #[test]
    fn remote_pr_key_matching_and_inbox_lookup_are_case_insensitive() {
        let mut state = AppState {
            is_headless_scene: true,
            selected_pr_key: Some("Octo/Repo#1".into()),
            remote_sse_generation: 1,
            ..Default::default()
        };
        state.remote_inbox_by_key.insert(
            normalized_pr_key("Octo/Repo#1"),
            RemoteInboxItem {
                summary: GitHubPullRequestSummary {
                    repo: "Octo/Repo".into(),
                    number: 1,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        assert!(state.remote_inbox_item("octo/repo#1").is_some());
        assert!(state.remote_inbox_item("OCTO/REPO#1").is_some());

        let mut tx = Tx::default();
        let _ = state.bg_tx.send(BackgroundMsg::RemoteSseEvent {
            generation: 1,
            event: RemoteServerEvent::PrStatus {
                repo: "octo/repo".into(),
                number: 1,
                review_status: RemoteReviewStatus::Reviewing,
                head_sha: Some("abc999".into()),
                error: None,
            },
        });
        assert!(state.drain_background(&mut tx));
        assert_eq!(state.active_pr_remote_status, RemoteReviewStatus::Reviewing);
        assert_eq!(
            state.remote_inbox_item("Octo/Repo#1").unwrap().head_sha,
            "abc999"
        );
    }

    #[test]
    fn inbox_filters_match_search_modes_and_quick_chips() {
        let mut state = AppState::default();
        state.load_demo_scene("overview");

        // Live Repo search without hitting Enter
        state.search_mode = SearchMode::Repo;
        state.search_edit = TextEdit::new("opencode");
        let prs = state.filtered_prs();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].repo, "anomalyco/opencode");

        // Author search strips leading @ cleanly
        state.search_mode = SearchMode::Author;
        state.search_edit = TextEdit::new("@fwang");
        let prs = state.filtered_prs();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].number, 51);

        // Reviewer search matches requested_reviewers
        state.search_mode = SearchMode::ReviewRequested;
        state.search_edit = TextEdit::new("ui-team");
        let prs = state.filtered_prs();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].number, 51);

        // Quick repo chip + InboxFilter compose cleanly
        state.clear_inbox_filters();
        state.selected_repo_filter = Some("anomalyco/rune".into());
        let (_, direct, team, all_rune) = state.filtered_prs_with_counts();
        assert_eq!(all_rune.len(), 3);
        assert_eq!(direct, 2);
        assert_eq!(team, 1);

        state.inbox_filter = InboxFilter::Team;
        let team_rune = state.filtered_prs();
        assert_eq!(team_rune.len(), 1);
        assert_eq!(team_rune[0].number, 51);
    }

    #[test]
    fn toast_stack_stacks_expands_and_handles_press_actions() {
        use rune_kit::toast_stack::{PEEK, SHRINK, ToastStackState};

        let mut state = AppState::default();
        let mut tx = Tx::default();

        state.push_toast(Tone::Info, "Synced 12 pull requests", None, &mut tx);
        state.push_toast(Tone::Success, "AI review ready", None, &mut tx);
        state.push_toast(
            Tone::Error,
            "AI review generation failed",
            Some("timed out".into()),
            &mut tx,
        );

        let entries = state.toast_stack.entries();
        assert_eq!(entries.len(), 3);
        let oldest_id = entries[0].id;
        let middle_id = entries[1].id;
        let newest_id = entries[2].id;
        assert_eq!(state.toast_stack.stack(), ToastStackState::Collapsed);

        let p_front = state.toast_stack.place(newest_id, |id| state.toast_height(id)).unwrap();
        let p_mid = state.toast_stack.place(middle_id, |id| state.toast_height(id)).unwrap();
        let p_old = state.toast_stack.place(oldest_id, |id| state.toast_height(id)).unwrap();

        assert_eq!(p_front.index, 0);
        assert_eq!(p_front.lift, 0.0);
        assert_eq!(p_front.scale, 1.0);
        assert!(p_front.content);

        assert_eq!(p_mid.index, 1);
        assert_eq!(p_mid.lift, PEEK);
        assert!((p_mid.scale - (1.0 - SHRINK)).abs() < 1e-6);
        assert!(!p_mid.content);

        assert_eq!(p_old.index, 2);
        assert_eq!(p_old.lift, 2.0 * PEEK);
        assert!((p_old.scale - (1.0 - 2.0 * SHRINK)).abs() < 1e-6);
        assert!(!p_old.content);

        // Hover expands all notifications cleanly with visible content
        state.set_toast_hover(true, &mut tx);
        assert!(state.toast_stack.stack().expanded());
        let p_mid_exp = state.toast_stack.place(middle_id, |id| state.toast_height(id)).unwrap();
        assert!(p_mid_exp.lift > PEEK);
        assert_eq!(p_mid_exp.scale, 1.0);
        assert!(p_mid_exp.content);

        // Escape collapses back
        assert!(state.collapse_toast_stack_on_escape(&mut tx));
        assert_eq!(state.toast_stack.stack(), ToastStackState::Collapsed);

        // Pressing Error toast opens ErrorLog modal and dismisses that toast
        let front_action = state.toast_stack.entries()[2].options.action;
        assert_eq!(front_action, ToastClickAction::OpenErrorLog);
        state.trigger_toast_press(newest_id, front_action, &mut tx);
        assert_eq!(state.modal, ActiveModal::ErrorLog);
        assert_eq!(state.toast_stack.entries().len(), 2);

        // Pressing "AI review ready" toast switches to Review tab and dismisses
        state.modal = ActiveModal::None;
        let review_action = state.toast_stack.entries()[1].options.action;
        assert_eq!(review_action, ToastClickAction::OpenReviewTab);
        state.trigger_toast_press(middle_id, review_action, &mut tx);
        assert_eq!(state.active_tab, WorkspaceTab::Review);
        assert_eq!(state.toast_stack.entries().len(), 1);
    }

    #[test]
    fn review_source_distinguishes_cloud_and_local_runs() {
        // 1. Neither Cloud nor Local has run -> defaults to Local ("Run Review")
        let mut state = AppState {
            selected_pr_key: Some("org/repo#42".into()),
            ..Default::default()
        };
        state.settings.remote_enabled = true;
        state.settings.remote_session_token = Some("tok".into());
        assert!(!state.has_cloud_review());
        assert!(!state.has_local_review());
        assert!(!state.is_active_review_pre_review());
        assert_eq!(state.default_review_source(), ReviewSource::Local);

        // 2. Cloud-only pre-review (Local has not run) -> defaults to Local ("Run Review")
        let mut cloud_review = make_review("2026-12-01T10:00:00Z", vec![]);
        cloud_review.source = Some(ReviewSource::Cloud);
        state.active_pr_remote_status = RemoteReviewStatus::Ready;
        state.active_pr_remote_review = Some(cloud_review.clone());
        state.set_active_review(Some(cloud_review.clone()));
        assert!(state.has_cloud_review());
        assert!(!state.has_local_review());
        assert!(state.is_active_review_pre_review());
        assert_eq!(state.default_review_source(), ReviewSource::Local);

        // 3. Legacy cached Cloud review (`source: None` matching remote) + tie backfill
        let legacy_cached = make_review("2026-12-01T10:00:00Z", vec![]);
        state.set_active_review(Some(legacy_cached.clone()));
        assert!(state.has_cloud_review());
        assert!(!state.has_local_review());
        assert!(state.is_active_review_pre_review());
        assert_eq!(state.default_review_source(), ReviewSource::Local);
        let (merged, adopted) = merge_remote_review(Some(legacy_cached), Some(cloud_review.clone()));
        assert!(!adopted);
        assert_eq!(merged.unwrap().source, Some(ReviewSource::Cloud));

        // 4. Local-only review (Cloud has not run) -> defaults to Local ("Re-run Review")
        let mut local_review = make_review("2026-12-01T11:00:00Z", vec![]);
        local_review.source = Some(ReviewSource::Local);
        state.active_pr_remote_status = RemoteReviewStatus::None;
        state.active_pr_remote_review = None;
        state.local_reviewed_pr_keys.insert(normalized_pr_key("org/repo#42"));
        state.set_active_review(Some(local_review.clone()));
        assert!(!state.has_cloud_review());
        assert!(state.has_local_review());
        assert!(!state.is_active_review_pre_review());
        assert_eq!(state.default_review_source(), ReviewSource::Local);

        // 5. Both Cloud and Local, last is Local -> defaults to Local ("Re-run Review")
        state.active_pr_remote_status = RemoteReviewStatus::Ready;
        state.active_pr_remote_review = Some(cloud_review.clone());
        state.set_active_review(Some(local_review));
        assert!(state.has_cloud_review());
        assert!(state.has_local_review());
        assert!(!state.is_active_review_pre_review());
        assert_eq!(state.default_review_source(), ReviewSource::Local);

        // 6. Cloud + Local, then user explicitly re-ran Cloud last -> defaults to Cloud ("Re-run Pre-review")
        let mut newer_cloud = make_review("2026-12-01T12:00:00Z", vec![]);
        newer_cloud.source = Some(ReviewSource::Cloud);
        state.active_pr_remote_review = Some(newer_cloud.clone());
        state.set_active_review(Some(newer_cloud));
        assert!(state.has_cloud_review());
        assert!(state.has_local_review());
        assert!(state.is_active_review_pre_review());
        assert_eq!(state.default_review_source(), ReviewSource::Cloud);
    }

    #[test]
    fn discarded_finding_stays_out_after_remote_bundle_rerun() {
        let mut state = AppState {
            is_headless_scene: true,
            selected_pr_key: Some("o/r#7".into()),
            active_pr: Some(GitHubPullRequestDetails {
                repo: "o/r".into(),
                pull_request_number: 7,
                title: "Queue fix".into(),
                author: "octocat".into(),
                head_sha: "sha1".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut f_keep = make_finding("f-keep", "Real race condition in queue worker.");
        f_keep.title = "Race condition in worker".into();
        f_keep.file_path = "src/queue.rs".into();
        f_keep.line_start = Some(20);
        f_keep.line_end = Some(22);

        let mut f_discard = make_finding("f-discard", "Avoid cloning string here.");
        f_discard.title = "Unnecessary string clone".into();
        f_discard.file_path = "src/queue.rs".into();
        f_discard.line_start = Some(50);
        f_discard.line_end = Some(51);

        let initial = make_review("2026-12-01T10:00:00Z", vec![f_keep.clone(), f_discard.clone()]);
        state.set_active_review(Some(initial));
        assert!(state.discard_finding_by_id("f-discard"));
        assert_eq!(state.active_pr_discarded_findings.len(), 1);
        assert_eq!(state.active_review.as_ref().unwrap().findings.len(), 1);

        // Simulate a newer auto-rerun bundle from Cloud on commit sha2 that re-emits the discarded finding
        let mut re_emitted = f_discard;
        re_emitted.id = "f-discard-v2".into();
        re_emitted.line_start = Some(54);
        re_emitted.line_end = Some(55);
        let bundle = RemotePrBundle {
            details: GitHubPullRequestDetails {
                repo: "o/r".into(),
                pull_request_number: 7,
                title: "Queue fix".into(),
                author: "octocat".into(),
                head_sha: "sha2".into(),
                ..Default::default()
            },
            review_status: RemoteReviewStatus::Ready,
            last_reviewed_sha: Some("sha2".into()),
            review_error: None,
            review: Some(make_review("2026-12-01T11:00:00Z", vec![f_keep, re_emitted])),
            transcript: vec![],
            follow_ups: vec![],
            has_session: true,
            discarded_findings: vec![],
        };
        state.apply_remote_bundle("o/r", 7, bundle);

        let active_ids: Vec<&str> = state
            .active_review
            .as_ref()
            .unwrap()
            .findings
            .iter()
            .map(|f| f.id.as_str())
            .collect();
        assert_eq!(active_ids, vec!["f-keep"]);
    }

    #[test]
    fn pr_details_loaded_preserves_diff_when_diff_arrived_after_remote_bundle() {
        let mut state = AppState {
            is_headless_scene: true,
            selected_pr_key: Some("o/r#42".into()),
            ..Default::default()
        };

        // 1. Fast remote bundle populates active_pr with empty diff and diff_loading = true.
        let bundle = RemotePrBundle {
            details: GitHubPullRequestDetails {
                repo: "o/r".into(),
                pull_request_number: 42,
                title: "Big PR".into(),
                author: "octocat".into(),
                head_sha: "sha-big".into(),
                changed_files_count: 15,
                ..Default::default()
            },
            review_status: RemoteReviewStatus::Ready,
            last_reviewed_sha: Some("sha-big".into()),
            review_error: None,
            review: None,
            transcript: vec![],
            follow_ups: vec![],
            has_session: false,
            discarded_findings: vec![],
        };
        state.apply_remote_bundle("o/r", 42, bundle);
        assert!(state.diff_loading);

        // 2. `gh pr diff` finishes BEFORE `gh api graphql` details.
        let sample_diff = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,2 @@\n fn a() {}\n+fn b() {}\n".to_string();
        let _ = state.bg_tx.send(BackgroundMsg::PrDiffLoaded {
            repo: "o/r".into(),
            number: 42,
            diff: sample_diff.clone(),
            diff_error: None,
        });
        let mut tx = Tx::default();
        assert!(state.drain_background(&mut tx));
        assert!(!state.diff_loading);
        assert_eq!(state.active_pr.as_ref().unwrap().diff, sample_diff);

        // 3. `gh` PR details arrive later with empty diff and expect_diff = true.
        let _ = state.bg_tx.send(BackgroundMsg::PrDetailsLoaded {
            repo: "o/r".into(),
            number: 42,
            result: Ok(GitHubPullRequestDetails {
                repo: "o/r".into(),
                pull_request_number: 42,
                title: "Big PR".into(),
                author: "octocat".into(),
                head_sha: "sha-big".into(),
                changed_files_count: 15,
                ..Default::default()
            }),
            saved_review: None,
            expect_diff: true,
        });
        assert!(state.drain_background(&mut tx));
        // Diff must be preserved and diff_loading must remain false.
        assert!(!state.diff_loading);
        assert_eq!(state.active_pr.as_ref().unwrap().diff, sample_diff);
        assert_eq!(state.diff.files().len(), 1);
    }

    #[test]
    fn quiet_remote_inbox_errors_do_not_spam_log_and_log_error_deduplicates() {
        let mut state = AppState {
            is_headless_scene: true,
            inbox_fetch_in_flight: true,
            ..Default::default()
        };
        let mut tx = Tx::default();

        // Transient quiet background poll 502 clears in-flight without spamming error_log.
        let _ = state.bg_tx.send(BackgroundMsg::RemoteInboxLoaded {
            generation: state.remote_sse_generation,
            quiet: true,
            result: Err(RemoteError::Http {
                status: 502,
                message: "Bad Gateway".into(),
            }),
        });
        state.drain_background(&mut tx);
        assert!(!state.inbox_fetch_in_flight);
        assert!(state.error_log.is_empty());

        // Consecutive identical manual errors collapse into one log entry.
        state.log_error("Remote inbox", "HTTP 502");
        state.log_error("Remote inbox", "HTTP 502");
        assert_eq!(state.error_log.len(), 1);
        state.log_error("Remote inbox", "HTTP 503");
        assert_eq!(state.error_log.len(), 2);
    }
}
