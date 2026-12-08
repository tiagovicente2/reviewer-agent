//! HTTP + SSE client for the remote Reviewer Agent server (`/api/v1`).
//!
//! The wire contract lives in `reviewer-agent-server/API_CONTRACT.md`. All
//! payloads are camelCase JSON. The server is read-only toward GitHub: every
//! publish / approve / request-changes action stays local via `crate::github`.
//!
//! Session tokens and GitHub tokens are never logged, formatted into errors, or
//! exposed through `Debug`.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use ureq::http::Response;
use ureq::{Agent, Body};

use crate::model::{
    DiscardedFinding, FollowUpMessage, FollowUpMode, RemoteFollowUpResponse, RemoteHealthResponse,
    RemoteInboxItem, RemoteInboxResponse, RemoteMeResponse, RemoteOAuthInitResponse,
    RemoteOAuthPollResponse, RemotePrBundle, RemoteReviewStatus, RemoteServerEvent,
    RemoteStatusResponse, RemoteTokenLoginResponse, RemoteTranscriptEntry, ReviewLanguage,
};
use crate::storage::{cache_dir, write_atomic_private};

const API_PREFIX: &str = "/api/v1";
pub const DEFAULT_REMOTE_SERVER_URL: &str = "https://reviewer.arpgg.io";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_JSON_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SESSION_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SSE_DATA_BYTES: usize = 8 * 1024 * 1024;
const SSE_MIN_BACKOFF: Duration = Duration::from_secs(1);
const SSE_MAX_BACKOFF: Duration = Duration::from_secs(30);
/// A connection that stays up at least this long resets the reconnect backoff.
const SSE_STABLE_AFTER: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteError {
    /// The configured base URL or repo/PR identifiers are invalid.
    Invalid(String),
    /// `401 Unauthorized`: the session token is missing, expired or revoked.
    Unauthorized,
    /// Any other non-2xx HTTP response.
    Http { status: u16, message: String },
    /// Network, TLS or timeout failure: the server is unreachable.
    Transport(String),
    /// The response body did not match the API contract.
    Decode(String),
}

impl RemoteError {
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Self::Unauthorized)
    }

    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Http { status: 404, .. })
    }
}

impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(msg) => write!(f, "{msg}"),
            Self::Unauthorized => {
                write!(
                    f,
                    "Remote session is not authorized (401). Sign in to the server again."
                )
            }
            Self::Http { status, message } if message.is_empty() => {
                write!(f, "Remote server returned HTTP {status}.")
            }
            Self::Http { status, message } => {
                write!(f, "Remote server returned HTTP {status}: {message}")
            }
            Self::Transport(msg) => write!(f, "Remote server unreachable: {msg}"),
            Self::Decode(msg) => write!(f, "Unexpected remote server response: {msg}"),
        }
    }
}

impl From<RemoteError> for String {
    fn from(err: RemoteError) -> Self {
        err.to_string()
    }
}

pub type RemoteResult<T> = Result<T, RemoteError>;

// ---------------------------------------------------------------------------
// URL & identifier validation
// ---------------------------------------------------------------------------

/// Normalizes a user-entered server URL: trims whitespace and trailing slashes,
/// strips a pasted `/api/v1` suffix, and accepts only `http://` or `https://`
/// URLs with a host and without query string, fragment or credentials.
pub fn normalize_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Remote server URL is empty.".to_string());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("Remote server URL must not contain whitespace.".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let (scheme, rest) = if lower.starts_with("https://") {
        ("https", &trimmed["https://".len()..])
    } else if lower.starts_with("http://") {
        ("http", &trimmed["http://".len()..])
    } else {
        return Err("Remote server URL must start with http:// or https://.".to_string());
    };
    if rest.contains('?') || rest.contains('#') {
        return Err("Remote server URL must not include a query string or fragment.".to_string());
    }

    let mut rest = rest.trim_end_matches('/');
    loop {
        let lowered = rest.to_ascii_lowercase();
        if lowered.ends_with(API_PREFIX) {
            rest = rest[..rest.len() - API_PREFIX.len()].trim_end_matches('/');
        } else {
            break;
        }
    }

    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() {
        return Err("Remote server URL is missing a host.".to_string());
    }
    if host.contains('@') {
        return Err("Remote server URL must not embed credentials.".to_string());
    }
    if let Some((_, port)) = host.rsplit_once(':')
        && !host.ends_with(']')
        && (port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()))
    {
        return Err("Remote server URL has an invalid port.".to_string());
    }
    Ok(format!("{scheme}://{rest}"))
}

fn is_valid_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 100
        && seg != "."
        && seg != ".."
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Splits and validates `owner/repo` so both segments are safe to place in a URL path.
pub fn split_repo(repo: &str) -> RemoteResult<(String, String)> {
    let trimmed = repo.trim();
    let Some((owner, name)) = trimmed.split_once('/') else {
        return Err(RemoteError::Invalid(format!(
            "Invalid repository `{trimmed}` (expected owner/repo)."
        )));
    };
    if !is_valid_segment(owner) || !is_valid_segment(name) {
        return Err(RemoteError::Invalid(format!(
            "Invalid repository `{trimmed}` (expected owner/repo)."
        )));
    }
    Ok((owner.to_string(), name.to_string()))
}

fn pr_path(repo: &str, number: u64) -> RemoteResult<String> {
    if number == 0 {
        return Err(RemoteError::Invalid(
            "Invalid pull request number 0.".to_string(),
        ));
    }
    let (owner, name) = split_repo(repo)?;
    Ok(format!("{API_PREFIX}/prs/{owner}/{name}/{number}"))
}

/// Local cache path for a downloaded remote Pi session JSONL file.
pub fn session_cache_path(repo: &str, number: u64) -> RemoteResult<PathBuf> {
    let (owner, name) = split_repo(repo)?;
    Ok(cache_dir()
        .join("remote-sessions")
        .join(format!("{owner}__{name}__{number}.jsonl")))
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct RemoteClient {
    base_url: String,
    token: Option<String>,
    agent: Agent,
}

impl std::fmt::Debug for RemoteClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteClient")
            .field("base_url", &self.base_url)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

fn build_agent(global_timeout: Option<Duration>) -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_global(global_timeout)
        .user_agent(concat!(
            "reviewer-agent-desktop/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .into()
}

fn transport_error(err: ureq::Error) -> RemoteError {
    RemoteError::Transport(err.to_string())
}

/// Extracts a short, human-readable message from an error response body.
fn error_message_from_body(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        for key in ["error", "message", "detail"] {
            if let Some(msg) = val.get(key).and_then(Value::as_str)
                && !msg.trim().is_empty()
            {
                return truncate_chars(msg.trim(), 300);
            }
        }
    }
    truncate_chars(trimmed, 300)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}…")
    }
}

fn check_status(mut resp: Response<Body>) -> RemoteResult<Response<Body>> {
    let status = resp.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(resp);
    }
    if status == 401 {
        return Err(RemoteError::Unauthorized);
    }
    let body = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()
        .unwrap_or_default();
    Err(RemoteError::Http {
        status,
        message: error_message_from_body(&body),
    })
}

fn read_json<T: DeserializeOwned>(mut resp: Response<Body>) -> RemoteResult<T> {
    resp.body_mut()
        .with_config()
        .limit(MAX_JSON_BYTES)
        .read_json::<T>()
        .map_err(|e| RemoteError::Decode(e.to_string()))
}

impl RemoteClient {
    /// Creates a client for `base_url` (normalized and validated). `token` is
    /// the server session bearer token, if signed in.
    pub fn new(base_url: &str, token: Option<&str>) -> RemoteResult<Self> {
        let base_url = normalize_base_url(base_url).map_err(RemoteError::Invalid)?;
        let token = token
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        Ok(Self {
            base_url,
            token,
            agent: build_agent(Some(REQUEST_TIMEOUT)),
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    fn bearer(&self) -> RemoteResult<String> {
        self.token
            .as_deref()
            .map(|t| format!("Bearer {t}"))
            .ok_or(RemoteError::Unauthorized)
    }

    fn get_json<T: DeserializeOwned>(&self, path: &str, auth: bool) -> RemoteResult<T> {
        let mut req = self
            .agent
            .get(self.url(path))
            .header("Accept", "application/json");
        if auth {
            req = req.header("Authorization", self.bearer()?);
        }
        let resp = req.call().map_err(transport_error)?;
        read_json(check_status(resp)?)
    }

    fn post_json<T: DeserializeOwned>(
        &self,
        path: &str,
        body: Option<Value>,
        auth: bool,
    ) -> RemoteResult<T> {
        let mut req = self
            .agent
            .post(self.url(path))
            .header("Accept", "application/json");
        if auth {
            req = req.header("Authorization", self.bearer()?);
        }
        let resp = match body {
            Some(body) => req.send_json(body),
            None => req.send_empty(),
        }
        .map_err(transport_error)?;
        read_json(check_status(resp)?)
    }

    // -- Unauthenticated ----------------------------------------------------

    /// `GET /api/v1/health`
    pub fn check_health(&self) -> RemoteResult<RemoteHealthResponse> {
        self.get_json(&format!("{API_PREFIX}/health"), false)
    }

    /// `POST /api/v1/auth/login/init`
    pub fn init_oauth_login(&self) -> RemoteResult<RemoteOAuthInitResponse> {
        self.post_json(&format!("{API_PREFIX}/auth/login/init"), None, false)
    }

    /// `GET /api/v1/auth/login/poll/{loginId}`
    pub fn poll_oauth_login(&self, login_id: &str) -> RemoteResult<RemoteOAuthPollResponse> {
        let id = login_id.trim();
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(RemoteError::Invalid("Invalid OAuth login id.".to_string()));
        }
        self.get_json(&format!("{API_PREFIX}/auth/login/poll/{id}"), false)
    }

    /// `POST /api/v1/auth/github-token` with a local `gh auth token` / PAT.
    pub fn connect_with_gh_token(
        &self,
        github_token: &str,
    ) -> RemoteResult<RemoteTokenLoginResponse> {
        let token = github_token.trim();
        if token.is_empty() {
            return Err(RemoteError::Invalid("GitHub token is empty.".to_string()));
        }
        self.post_json(
            &format!("{API_PREFIX}/auth/github-token"),
            Some(json!({ "token": token })),
            false,
        )
    }

    // -- Authenticated ------------------------------------------------------

    /// `GET /api/v1/me`
    pub fn fetch_me(&self) -> RemoteResult<RemoteMeResponse> {
        self.get_json(&format!("{API_PREFIX}/me"), true)
    }

    /// `POST /api/v1/me/preferences` — syncs per-user review language and active custom instruction.
    pub fn update_preferences(
        &self,
        review_language: ReviewLanguage,
        custom_instructions: &str,
    ) -> RemoteResult<Value> {
        self.post_json(
            &format!("{API_PREFIX}/me/preferences"),
            Some(json!({
                "reviewLanguage": review_language.as_str(),
                "customInstructions": custom_instructions.trim(),
            })),
            true,
        )
    }

    /// `GET /api/v1/inbox`
    pub fn fetch_inbox(&self) -> RemoteResult<Vec<RemoteInboxItem>> {
        let resp: RemoteInboxResponse = self.get_json(&format!("{API_PREFIX}/inbox"), true)?;
        Ok(resp.items)
    }

    /// `GET /api/v1/prs/{owner}/{repo}/{number}`
    pub fn fetch_pr_bundle(&self, repo: &str, number: u64) -> RemoteResult<RemotePrBundle> {
        self.get_json(&pr_path(repo, number)?, true)
    }

    /// `POST /api/v1/prs/{owner}/{repo}/{number}/discarded-findings`
    pub fn record_discarded_finding(
        &self,
        repo: &str,
        number: u64,
        discarded: &DiscardedFinding,
    ) -> RemoteResult<Value> {
        let path = format!("{}/discarded-findings", pr_path(repo, number)?);
        let payload = serde_json::to_value(discarded)
            .map_err(|e| RemoteError::Decode(format!("Invalid discarded finding payload: {e}")))?;
        self.post_json(&path, Some(payload), true)
    }

    /// `GET /api/v1/prs/{owner}/{repo}/{number}/session`, written atomically to
    /// `cache_dir()/remote-sessions/`. Returns `Ok(None)` when the server has
    /// no session for this PR (404 or empty body).
    pub fn download_session_jsonl(&self, repo: &str, number: u64) -> RemoteResult<Option<PathBuf>> {
        let path = format!("{}/session", pr_path(repo, number)?);
        let dest = session_cache_path(repo, number)?;
        let download_agent = build_agent(Some(DOWNLOAD_TIMEOUT));
        let resp = download_agent
            .get(self.url(&path))
            .header("Accept", "application/x-ndjson")
            .header("Authorization", self.bearer()?)
            .call()
            .map_err(transport_error)?;
        let mut resp = match check_status(resp) {
            Ok(resp) => resp,
            Err(err) if err.is_not_found() => return Ok(None),
            Err(err) => return Err(err),
        };
        let content = resp
            .body_mut()
            .with_config()
            .limit(MAX_SESSION_BYTES)
            .read_to_string()
            .map_err(|e| RemoteError::Transport(e.to_string()))?;
        if content.trim().is_empty() {
            return Ok(None);
        }
        write_atomic_private(&dest, &content).map_err(RemoteError::Decode)?;
        Ok(Some(dest))
    }

    /// `POST /api/v1/prs/{owner}/{repo}/{number}/follow-up`
    pub fn send_follow_up(
        &self,
        repo: &str,
        number: u64,
        message: &str,
        mode: FollowUpMode,
    ) -> RemoteResult<RemoteFollowUpResponse> {
        let text = message.trim();
        if text.is_empty() {
            return Err(RemoteError::Invalid(
                "Follow-up message is empty.".to_string(),
            ));
        }
        self.post_json(
            &format!("{}/follow-up", pr_path(repo, number)?),
            Some(json!({ "message": text, "mode": mode })),
            true,
        )
    }

    /// `POST /api/v1/prs/{owner}/{repo}/{number}/re-review`
    pub fn trigger_rereview(&self, repo: &str, number: u64) -> RemoteResult<RemoteStatusResponse> {
        self.post_json(&format!("{}/re-review", pr_path(repo, number)?), None, true)
    }

    /// `POST /api/v1/watcher/sync`
    pub fn trigger_sync(&self) -> RemoteResult<RemoteStatusResponse> {
        self.post_json(&format!("{API_PREFIX}/watcher/sync"), None, true)
    }

    // -- Server-Sent Events -------------------------------------------------

    /// Runs the `GET /api/v1/events` stream on the calling thread, reconnecting
    /// with exponential backoff (1s..30s) until `stop` is set or the server
    /// answers `401 Unauthorized`. Status changes go to `on_status`, decoded
    /// events to `on_event`. Neither callback fires after `stop` is observed.
    pub fn stream_events(
        &self,
        stop: &AtomicBool,
        mut on_status: impl FnMut(RemoteStreamStatus),
        mut on_event: impl FnMut(RemoteServerEvent),
    ) {
        let Ok(bearer) = self.bearer() else {
            on_status(RemoteStreamStatus::Unauthorized);
            return;
        };
        // No global/total-body timeout: the stream is long-lived. Connect,
        // response-header, and per-read timeouts still bound dead/half-open
        // sockets (the server sends SSE keep-alives every 15s).
        let agent: Agent = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(Duration::from_secs(20)))
            .timeout_per_read(Some(Duration::from_secs(45)))
            .user_agent(concat!(
                "reviewer-agent-desktop/",
                env!("CARGO_PKG_VERSION")
            ))
            .build()
            .into();
        let url = self.url(&format!("{API_PREFIX}/events"));
        let mut backoff = SSE_MIN_BACKOFF;

        while !stop.load(Ordering::Relaxed) {
            on_status(RemoteStreamStatus::Connecting);
            let started = Instant::now();
            let resp = agent
                .get(&url)
                .header("Accept", "text/event-stream")
                .header("Cache-Control", "no-cache")
                .header("Authorization", &bearer)
                .call()
                .map_err(transport_error)
                .and_then(check_status);
            if stop.load(Ordering::Relaxed) {
                return;
            }

            let outcome = match resp {
                Err(RemoteError::Unauthorized) => {
                    on_status(RemoteStreamStatus::Unauthorized);
                    return;
                }
                Err(err) => Err(err.to_string()),
                Ok(resp) => {
                    on_status(RemoteStreamStatus::Connected);
                    read_event_stream(resp.into_body(), stop, &mut on_event)
                }
            };
            if stop.load(Ordering::Relaxed) {
                return;
            }

            if started.elapsed() >= SSE_STABLE_AFTER {
                backoff = SSE_MIN_BACKOFF;
            }
            let reason = match outcome {
                Ok(()) => "Event stream closed by server".to_string(),
                Err(err) => err,
            };
            on_status(RemoteStreamStatus::Reconnecting {
                error: reason,
                retry_in: backoff,
            });
            if !sleep_unless_stopped(backoff, stop) {
                return;
            }
            backoff = next_backoff(backoff);
        }
    }
}

/// Connection lifecycle of [`RemoteClient::stream_events`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteStreamStatus {
    Connecting,
    Connected,
    Reconnecting {
        error: String,
        retry_in: Duration,
    },
    /// The server rejected the session (401); the loop has exited.
    Unauthorized,
}

pub fn next_backoff(current: Duration) -> Duration {
    (current * 2).clamp(SSE_MIN_BACKOFF, SSE_MAX_BACKOFF)
}

/// Sleeps `dur` in short slices; returns `false` as soon as `stop` is set.
fn sleep_unless_stopped(dur: Duration, stop: &AtomicBool) -> bool {
    let deadline = Instant::now() + dur;
    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100).min(deadline - Instant::now()));
    }
    !stop.load(Ordering::Relaxed)
}

fn read_event_stream(
    body: Body,
    stop: &AtomicBool,
    on_event: &mut impl FnMut(RemoteServerEvent),
) -> Result<(), String> {
    let mut reader = BufReader::new(body.into_reader());
    let mut parser = SseParser::default();
    let mut buf = Vec::with_capacity(1024);
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        buf.clear();
        let n = reader
            .read_until(b'\n', &mut buf)
            .map_err(|e| e.to_string())?;
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if n == 0 {
            // EOF: dispatch a final frame only if it was terminated properly.
            return Ok(());
        }
        let line = String::from_utf8_lossy(&buf);
        if let Some(frame) = parser.feed_line(&line) {
            match parse_server_event(&frame.event, &frame.data) {
                Ok(Some(event)) => on_event(event),
                Ok(None) => {}
                Err(err) => eprintln!("[remote] ignoring malformed `{}` event: {err}", frame.event),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// SSE framing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SseFrame {
    pub event: String,
    pub data: String,
    pub id: Option<String>,
}

/// Incremental `text/event-stream` parser (WHATWG framing): `event:`/`data:`/
/// `id:` fields, multi-line `data:` joined with `\n`, `:` comment lines
/// (keep-alives) ignored, and a blank line dispatching the frame.
#[derive(Debug, Default)]
pub struct SseParser {
    event: String,
    data: String,
    has_data: bool,
    last_id: Option<String>,
}

impl SseParser {
    /// Feeds one line (with or without its trailing `\n` / `\r\n`). Returns a
    /// frame when a blank line terminates an event that carried data.
    pub fn feed_line(&mut self, raw: &str) -> Option<SseFrame> {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let line = line.strip_suffix('\r').unwrap_or(line);

        if line.is_empty() {
            let frame = self.has_data.then(|| SseFrame {
                event: if self.event.is_empty() {
                    "message".to_string()
                } else {
                    std::mem::take(&mut self.event)
                },
                data: std::mem::take(&mut self.data),
                id: self.last_id.clone(),
            });
            self.event.clear();
            self.data.clear();
            self.has_data = false;
            return frame;
        }
        if line.starts_with(':') {
            return None;
        }

        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" => {
                if self.data.len() + value.len() > MAX_SSE_DATA_BYTES {
                    // Oversized frame: drop it rather than grow without bound.
                    self.data.clear();
                    self.has_data = false;
                    return None;
                }
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(value);
                self.has_data = true;
            }
            "id" if !value.contains('\0') => self.last_id = Some(value.to_string()),
            _ => {}
        }
        None
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrStatusPayload {
    repo: String,
    number: u64,
    #[serde(default)]
    review_status: RemoteReviewStatus,
    #[serde(default)]
    head_sha: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TranscriptPayload {
    repo: String,
    number: u64,
    entry: RemoteTranscriptEntry,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FollowUpDeltaPayload {
    repo: String,
    number: u64,
    follow_up_id: String,
    #[serde(default)]
    delta: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FollowUpDonePayload {
    repo: String,
    number: u64,
    follow_up_id: String,
    message: FollowUpMessage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewReadyPayload {
    repo: String,
    number: u64,
    #[serde(default)]
    head_sha: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewFailedPayload {
    repo: String,
    number: u64,
    #[serde(default)]
    error: Option<String>,
}

fn decode<T: DeserializeOwned>(event: &str, data: &str) -> Result<T, String> {
    serde_json::from_str(data).map_err(|e| format!("invalid `{event}` payload: {e}"))
}

/// Decodes one SSE frame. Unknown event names yield `Ok(None)` so newer
/// servers can add events without breaking older desktop builds.
pub fn parse_server_event(event: &str, data: &str) -> Result<Option<RemoteServerEvent>, String> {
    let ev = match event {
        "inbox_updated" => RemoteServerEvent::InboxUpdated,
        "pr_status" => {
            let p: PrStatusPayload = decode(event, data)?;
            RemoteServerEvent::PrStatus {
                repo: p.repo,
                number: p.number,
                review_status: p.review_status,
                head_sha: p.head_sha,
                error: p.error,
            }
        }
        "transcript" => {
            let p: TranscriptPayload = decode(event, data)?;
            RemoteServerEvent::Transcript {
                repo: p.repo,
                number: p.number,
                entry: p.entry,
            }
        }
        "follow_up_delta" => {
            let p: FollowUpDeltaPayload = decode(event, data)?;
            RemoteServerEvent::FollowUpDelta {
                repo: p.repo,
                number: p.number,
                follow_up_id: p.follow_up_id,
                delta: p.delta,
            }
        }
        "follow_up_done" => {
            let p: FollowUpDonePayload = decode(event, data)?;
            RemoteServerEvent::FollowUpDone {
                repo: p.repo,
                number: p.number,
                follow_up_id: p.follow_up_id,
                message: p.message,
            }
        }
        "review_ready" => {
            let p: ReviewReadyPayload = decode(event, data)?;
            RemoteServerEvent::ReviewReady {
                repo: p.repo,
                number: p.number,
                head_sha: p.head_sha,
            }
        }
        "review_failed" => {
            let p: ReviewFailedPayload = decode(event, data)?;
            RemoteServerEvent::ReviewFailed {
                repo: p.repo,
                number: p.number,
                error: p.error,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(ev))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FollowUpOrigin, FollowUpRole, TranscriptKind};

    #[test]
    fn normalizes_and_validates_base_urls() {
        assert_eq!(
            normalize_base_url("  https://reviewer.example.com/ ").unwrap(),
            "https://reviewer.example.com"
        );
        assert_eq!(
            normalize_base_url("HTTP://localhost:8787///").unwrap(),
            "http://localhost:8787"
        );
        assert_eq!(
            normalize_base_url("https://example.com/reviewer/api/v1/").unwrap(),
            "https://example.com/reviewer"
        );
        assert_eq!(
            normalize_base_url("http://[::1]:8080").unwrap(),
            "http://[::1]:8080"
        );
        assert!(normalize_base_url("").is_err());
        assert!(normalize_base_url("ftp://example.com").is_err());
        assert!(normalize_base_url("example.com").is_err());
        assert!(normalize_base_url("https://").is_err());
        assert!(normalize_base_url("https://exa mple.com").is_err());
        assert!(normalize_base_url("https://example.com/?x=1").is_err());
        assert!(normalize_base_url("https://user:pw@example.com").is_err());
        assert!(normalize_base_url("https://example.com:abc").is_err());
    }

    #[test]
    fn validates_repo_segments_and_builds_paths() {
        assert_eq!(
            split_repo("anomalyco/rune").unwrap(),
            ("anomalyco".to_string(), "rune".to_string())
        );
        assert_eq!(pr_path("o/r.rs", 42).unwrap(), "/api/v1/prs/o/r.rs/42");
        assert!(split_repo("no-slash").is_err());
        assert!(split_repo("a/b/c").is_err());
        assert!(split_repo("../etc").is_err());
        assert!(split_repo("o/..").is_err());
        assert!(split_repo("o/r?x=1").is_err());
        assert!(pr_path("o/r", 0).is_err());
        let path = session_cache_path("o/r", 7).unwrap();
        assert!(path.ends_with("remote-sessions/o__r__7.jsonl"));
    }

    #[test]
    fn client_debug_redacts_token() {
        let client = RemoteClient::new("https://example.com/", Some("secret-token")).unwrap();
        assert_eq!(client.base_url(), "https://example.com");
        assert!(client.has_token());
        let dbg = format!("{client:?}");
        assert!(!dbg.contains("secret-token"));
        assert!(dbg.contains("<redacted>"));
        assert!(RemoteClient::new("not a url", None).is_err());
    }

    #[test]
    fn parses_sse_frames_with_multiline_data_and_keepalives() {
        let mut parser = SseParser::default();
        let stream = ": keep-alive\n\
                      event: pr_status\n\
                      data: {\"repo\":\"o/r\",\n\
                      data: \"number\":142,\"reviewStatus\":\"reviewing\",\"headSha\":\"abc\",\"error\":null}\r\n\
                      \n\
                      : ping\n\
                      \n\
                      data: hello\n\
                      \n\
                      event: inbox_updated\n\
                      data: {}\n\
                      \n";
        let frames: Vec<SseFrame> = stream
            .split_inclusive('\n')
            .filter_map(|l| parser.feed_line(l))
            .collect();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].event, "pr_status");
        assert_eq!(
            frames[0].data,
            "{\"repo\":\"o/r\",\n\"number\":142,\"reviewStatus\":\"reviewing\",\"headSha\":\"abc\",\"error\":null}"
        );
        assert_eq!(frames[1].event, "message");
        assert_eq!(frames[1].data, "hello");
        assert_eq!(frames[2].event, "inbox_updated");

        let ev = parse_server_event(&frames[0].event, &frames[0].data)
            .unwrap()
            .unwrap();
        assert_eq!(
            ev,
            RemoteServerEvent::PrStatus {
                repo: "o/r".into(),
                number: 142,
                review_status: RemoteReviewStatus::Reviewing,
                head_sha: Some("abc".into()),
                error: None,
            }
        );
        assert_eq!(ev.pr_key().as_deref(), Some("o/r#142"));
        assert_eq!(
            parse_server_event("inbox_updated", "{}").unwrap(),
            Some(RemoteServerEvent::InboxUpdated)
        );
        assert_eq!(parse_server_event("message", "hello").unwrap(), None);
        assert!(parse_server_event("pr_status", "not json").is_err());
    }

    #[test]
    fn sse_field_without_space_and_event_reset_between_frames() {
        let mut parser = SseParser::default();
        assert!(parser.feed_line("event:transcript").is_none());
        assert!(parser.feed_line("id: 7").is_none());
        assert!(parser
            .feed_line(r#"data:{"repo":"o/r","number":1,"entry":{"kind":"check","target":"src/main.rs","text":"Reading"}}"#)
            .is_none());
        let frame = parser.feed_line("").unwrap();
        assert_eq!(frame.event, "transcript");
        assert_eq!(frame.id.as_deref(), Some("7"));
        let ev = parse_server_event(&frame.event, &frame.data)
            .unwrap()
            .unwrap();
        let RemoteServerEvent::Transcript { entry, .. } = ev else {
            panic!("expected transcript");
        };
        assert_eq!(
            entry.to_transcript_entry().kind,
            TranscriptKind::Check {
                target: Some("src/main.rs".into())
            }
        );
        // An event line without data dispatches nothing and does not leak.
        assert!(parser.feed_line("event: review_ready").is_none());
        assert!(parser.feed_line("").is_none());
        assert!(parser.feed_line("data: x").is_none());
        assert_eq!(parser.feed_line("").unwrap().event, "message");
    }

    #[test]
    fn parses_all_follow_up_and_review_events() {
        let delta = parse_server_event(
            "follow_up_delta",
            r#"{"repo":"o/r","number":3,"followUpId":"fu-1","delta":"Hel"}"#,
        )
        .unwrap()
        .unwrap();
        assert!(
            matches!(delta, RemoteServerEvent::FollowUpDelta { ref follow_up_id, ref delta, .. } if follow_up_id == "fu-1" && delta == "Hel")
        );

        let done = parse_server_event(
            "follow_up_done",
            r#"{"repo":"o/r","number":3,"followUpId":"fu-1","message":{"id":"fu-1-a","role":"assistant","origin":"server","text":"Hello","createdAt":"2026-11-24T12:00:00Z"}}"#,
        )
        .unwrap()
        .unwrap();
        let RemoteServerEvent::FollowUpDone { message, .. } = done else {
            panic!("expected follow_up_done");
        };
        assert_eq!(message.role, FollowUpRole::Assistant);
        assert_eq!(message.origin, FollowUpOrigin::Remote);

        assert!(matches!(
            parse_server_event(
                "review_ready",
                r#"{"repo":"o/r","number":3,"headSha":"abc"}"#
            )
            .unwrap(),
            Some(RemoteServerEvent::ReviewReady {
                head_sha: Some(_),
                ..
            })
        ));
        assert!(matches!(
            parse_server_event(
                "review_failed",
                r#"{"repo":"o/r","number":3,"error":"boom"}"#
            )
            .unwrap(),
            Some(RemoteServerEvent::ReviewFailed { error: Some(_), .. })
        ));
    }

    #[test]
    fn follow_up_origin_accepts_remote_server_and_local() {
        let parse = |s: &str| serde_json::from_str::<FollowUpOrigin>(s).unwrap();
        assert_eq!(parse("\"remote\""), FollowUpOrigin::Remote);
        assert_eq!(parse("\"server\""), FollowUpOrigin::Remote);
        assert_eq!(parse("\"local\""), FollowUpOrigin::Local);
        assert!(serde_json::from_str::<FollowUpOrigin>("\"cloud\"").is_err());
        assert_eq!(
            serde_json::to_string(&FollowUpOrigin::Remote).unwrap(),
            "\"remote\""
        );
        assert_eq!(
            serde_json::to_string(&FollowUpOrigin::Local).unwrap(),
            "\"local\""
        );
        assert_eq!(
            serde_json::to_string(&FollowUpMode::FollowUp).unwrap(),
            "\"follow_up\""
        );
        assert_eq!(
            serde_json::to_string(&FollowUpMode::Steer).unwrap(),
            "\"steer\""
        );
    }

    #[test]
    fn decodes_contract_payloads() {
        let inbox: RemoteInboxResponse = serde_json::from_str(
            r#"{"items":[{"summary":{"id":"PR_1","number":142,"title":"feat","repo":"o/r","author":"octocat","url":"https://github.com/o/r/pull/142","updatedAt":"2026-11-24T12:00:00Z","isDraft":false,"reviewRequestType":"direct","requestedReviewers":["me"]},"headSha":"abc","reviewStatus":"ready","lastReviewedSha":"abc","findingCount":3,"highOrCriticalCount":1,"verdictRecommendation":"request_changes","hasSession":true,"reviewError":null,"updatedAt":"2026-11-24T12:05:00Z"}]}"#,
        )
        .unwrap();
        let item = &inbox.items[0];
        assert_eq!(item.key(), "o/r#142");
        assert_eq!(item.review_status, RemoteReviewStatus::Ready);
        assert_eq!(item.high_or_critical_count, 1);
        assert!(item.has_session);

        let poll: RemoteOAuthPollResponse = serde_json::from_str(
            r#"{"status":"complete","sessionToken":"tok-xyz","githubLogin":"octocat","error":null}"#,
        )
        .unwrap();
        assert!(!format!("{poll:?}").contains("tok-xyz"));

        let health: RemoteHealthResponse = serde_json::from_str(
            r#"{"status":"ok","version":"0.1.0","watcherActive":true,"authenticatedUser":"me","oauthConfigured":true}"#,
        )
        .unwrap();
        assert!(health.oauth_configured);
        assert_eq!(error_message_from_body(r#"{"error":"nope"}"#), "nope");
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let mut b = SSE_MIN_BACKOFF;
        let mut seen = Vec::new();
        for _ in 0..7 {
            seen.push(b.as_secs());
            b = next_backoff(b);
        }
        assert_eq!(seen, vec![1, 2, 4, 8, 16, 30, 30]);
        let stop = AtomicBool::new(true);
        assert!(!sleep_unless_stopped(Duration::from_secs(5), &stop));
    }
}
