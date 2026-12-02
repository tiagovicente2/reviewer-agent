use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::model::{
    ChangedFile, GitHubAuthState, GitHubPullRequestDetails, GitHubPullRequestReview,
    GitHubPullRequestReviewRequest, GitHubPullRequestReviewThread, GitHubPullRequestSummary,
    GitHubThreadComment, ReviewFinding, ReviewFindingPublication, ReviewRequestType,
    ReviewSubmitEvent, SearchMode,
};
use crate::policy::{
    build_finding_comment_key, build_thread_comment_keys, format_finding_comment_body,
    is_publishable_finding, sanitize_review_text,
};
use crate::process::{
    command_exists, run_command, run_command_bytes, run_command_cancellable,
    run_command_streaming_cancellable,
};
use crate::storage::{now_iso_timestamp, PullRequestCache};

const GH_ENV: &[(&str, &str)] = &[("GH_PROMPT_DISABLED", "1")];
const AUTH_CACHE_TTL: Duration = Duration::from_secs(30);

static AUTH_CACHE: OnceLock<Mutex<Option<(Instant, GitHubAuthState)>>> = OnceLock::new();

fn auth_cache() -> &'static Mutex<Option<(Instant, GitHubAuthState)>> {
    AUTH_CACHE.get_or_init(|| Mutex::new(None))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPrRef {
    pub repo: String,
    pub number: u64,
}

pub fn parse_pull_request_query(query: &str) -> Option<ParsedPrRef> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Check https://github.com/<owner>/<repo>/pull/<number>
    if let Some(rest) = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
        .or_else(|| trimmed.strip_prefix("github.com/"))
    {
        let parts: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() >= 4 && (parts[2] == "pull" || parts[2] == "pulls") {
            let owner = parts[0];
            let repo = parts[1];
            let num_str: String = parts[3]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if is_valid_slug(owner)
                && is_valid_slug(repo)
                && let Ok(number) = num_str.parse::<u64>()
                && number > 0
            {
                return Some(ParsedPrRef {
                    repo: format!("{owner}/{repo}"),
                    number,
                });
            }
        }
    }

    // Check <owner>/<repo>#<number> or <owner>/<repo> <number>
    let pair = trimmed
        .split_once('#')
        .or_else(|| trimmed.split_once(char::is_whitespace));
    if let Some((repo_part, num_part)) = pair
        && let Some((owner, repo)) = repo_part.trim().split_once('/')
        && is_valid_slug(owner)
        && is_valid_slug(repo)
        && let Ok(number) = num_part.trim().trim_start_matches('#').parse::<u64>()
        && number > 0
    {
        return Some(ParsedPrRef {
            repo: format!("{owner}/{repo}"),
            number,
        });
    }

    None
}

fn is_valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn resolve_asset_url(target: &str, repo: &str, head_ref: &str) -> String {
    let trimmed = target.trim();
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("data:")
    {
        return trimmed.to_string();
    }
    let clean = trimmed.trim_start_matches("./").trim_start_matches('/');
    if clean.starts_with("user-attachments/assets/") {
        return format!("https://github.com/{clean}");
    }
    if clean.starts_with("assets/") && !repo.trim().is_empty() {
        return format!("https://github.com/{repo}/{clean}");
    }
    let branch = if head_ref.trim().is_empty() {
        "HEAD"
    } else {
        head_ref.trim()
    };
    format!("https://raw.githubusercontent.com/{repo}/{branch}/{clean}")
}

fn convert_html_imgs_to_markdown(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;

    while let Some(rel_start) = lower[pos..].find("<img") {
        let start = pos + rel_start;
        out.push_str(&input[pos..start]);
        let after_tag = &input[start..];
        let Some(rel_end) = after_tag.find('>') else {
            out.push_str(after_tag);
            pos = input.len();
            break;
        };
        let tag = &after_tag[..=rel_end];
        if let Some(src) = extract_html_attr(tag, "src") {
            let alt = extract_html_attr(tag, "alt").unwrap_or_else(|| "image".to_string());
            out.push_str(&format!("![{alt}]({src})"));
        } else {
            out.push_str(tag);
        }
        pos = start + rel_end + 1;
    }
    out.push_str(&input[pos..]);
    out
}

fn extract_html_attr(tag: &str, attr_name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let idx = lower.find(&needle)?;
    let rest = tag[idx + needle.len()..].trim_start();
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let after_q = &rest[quote.len_utf8()..];
        let end = after_q.find(quote)?;
        return Some(after_q[..end].trim().to_string());
    }
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    Some(rest[..end].trim_end_matches(['/', '>']).to_string())
}

pub fn rewrite_github_asset_urls(markdown: &str, repo: &str, head_ref: &str) -> String {
    if markdown.trim().is_empty() || repo.trim().is_empty() {
        return markdown.to_string();
    }
    let with_md_imgs = convert_html_imgs_to_markdown(markdown);
    // Rewrite markdown relative image links ![alt](./path) or ![alt](assets/...)
    let mut out = String::with_capacity(with_md_imgs.len());
    let mut rest = with_md_imgs.as_str();
    while let Some(idx) = rest.find("![") {
        out.push_str(&rest[..idx]);
        let after_bang = &rest[idx..];
        if let Some(close_bracket) = after_bang.find("](") {
            let prefix = &after_bang[..close_bracket + 2];
            let after_paren = &after_bang[close_bracket + 2..];
            if let Some(end_paren) = after_paren.find(')') {
                let target = after_paren[..end_paren].trim();
                let target_url = target.split_whitespace().next().unwrap_or(target);
                out.push_str(prefix);
                out.push_str(&resolve_asset_url(target_url, repo, head_ref));
                out.push(')');
                rest = &after_paren[end_paren + 1..];
                continue;
            }
        }
        out.push_str("![");
        rest = &after_bang[2..];
    }
    out.push_str(rest);
    out
}

pub fn extract_markdown_image_urls(markdown: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut rest = markdown;
    while let Some(idx) = rest.find("![") {
        let after_bang = &rest[idx + 2..];
        if let Some(close_bracket) = after_bang.find("](") {
            let after_paren = &after_bang[close_bracket + 2..];
            if let Some(end_paren) = after_paren.find(')') {
                let raw_target = after_paren[..end_paren].trim();
                let url = raw_target
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_matches(['<', '>']);
                if (url.starts_with("https://") || url.starts_with("http://"))
                    && !urls.iter().any(|u| u == url)
                {
                    urls.push(url.to_string());
                }
                rest = &after_paren[end_paren + 1..];
                continue;
            }
        }
        rest = after_bang;
    }
    urls
}

fn is_github_image_host(url: &str) -> bool {
    let after_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or("");
    let host = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        host.as_str(),
        "github.com"
            | "raw.githubusercontent.com"
            | "gist.githubusercontent.com"
            | "objects.githubusercontent.com"
            | "user-images.githubusercontent.com"
            | "private-user-images.githubusercontent.com"
            | "avatars.githubusercontent.com"
            | "repository-images.githubusercontent.com"
    )
}

pub fn fetch_github_asset_bytes(url: &str) -> Result<Vec<u8>, String> {
    if !is_github_image_host(url) {
        return Err("Only GitHub asset URLs are fetched.".to_string());
    }

    let is_api_url = url.starts_with("https://api.github.com/");
    if !is_api_url
        && command_exists("curl")
        && let Ok((bytes, _stderr, code)) = run_command_bytes(
            "curl",
            &["-fsSL", "--max-time", "15", url],
            &[],
            Duration::from_secs(20),
        )
        && code == 0
        && !bytes.is_empty()
    {
        return Ok(bytes);
    }

    if let Ok((bytes, _stderr, code)) = run_command_bytes(
        "gh",
        &[
            "api",
            url,
            "--method",
            "GET",
            "--header",
            "Accept: application/octet-stream",
        ],
        GH_ENV,
        Duration::from_secs(20),
    ) && code == 0
        && !bytes.is_empty()
    {
        return Ok(bytes);
    }

    if is_api_url
        && command_exists("curl")
        && let Ok((bytes, stderr, code)) = run_command_bytes(
            "curl",
            &["-fsSL", "--max-time", "15", url],
            &[],
            Duration::from_secs(20),
        )
    {
        if code == 0 && !bytes.is_empty() {
            return Ok(bytes);
        }
        if !stderr.trim().is_empty() {
            return Err(stderr.trim().to_string());
        }
    }

    Err(format!("Failed to download GitHub asset `{url}`."))
}

/// Reads the local GitHub CLI token (`gh auth token --hostname github.com`) so it
/// can be exchanged for a remote server session. The token is never logged and
/// is not included in any error message.
pub fn get_local_gh_token() -> Result<String, String> {
    if !command_exists("gh") {
        return Err(
            "GitHub CLI (`gh`) is not installed or not in PATH. Install it from https://cli.github.com/."
                .to_string(),
        );
    }
    let res = run_command(
        "gh",
        &["auth", "token", "--hostname", "github.com"],
        None,
        GH_ENV,
        Duration::from_secs(15),
    )?;
    let token = res.stdout.trim();
    if res.is_success() && !token.is_empty() && !token.contains(char::is_whitespace) {
        return Ok(token.to_string());
    }
    let stderr = res.stderr.trim();
    if stderr.is_empty() {
        Err("GitHub CLI is not authenticated. Run `gh auth login` first.".to_string())
    } else {
        Err(format!("Failed to read GitHub CLI token: {stderr}"))
    }
}

pub fn check_auth_status() -> GitHubAuthState {
    {
        let guard = auth_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, state)) = guard.as_ref()
            && at.elapsed() < AUTH_CACHE_TTL
        {
            return state.clone();
        }
    }
    check_auth_status_uncached()
}

pub fn check_auth_status_uncached() -> GitHubAuthState {
    if !command_exists("gh") {
        let state = GitHubAuthState {
            cli_installed: false,
            authenticated: false,
            username: None,
            error: Some(
                "GitHub CLI (`gh`) is not installed or not in PATH. Install it from https://cli.github.com/."
                    .to_string(),
            ),
        };
        let mut guard = auth_cache().lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some((Instant::now(), state.clone()));
        return state;
    }

    let status = run_command(
        "gh",
        &["auth", "status", "--hostname", "github.com"],
        None,
        GH_ENV,
        Duration::from_secs(8),
    );

    let state = match status {
        Ok(res) if res.is_success() => {
            let combined = format!("{}\n{}", res.stdout, res.stderr);
            let username = extract_username_from_status(&combined).or_else(fetch_viewer_login);
            GitHubAuthState {
                cli_installed: true,
                authenticated: true,
                username,
                error: None,
            }
        }
        Ok(res) => {
            let err_msg = first_non_empty(&res.stderr, &res.stdout);
            GitHubAuthState {
                cli_installed: true,
                authenticated: false,
                username: None,
                error: Some(if err_msg.is_empty() {
                    "Not authenticated with GitHub CLI. Run `gh auth login`.".to_string()
                } else {
                    err_msg
                }),
            }
        }
        Err(err) => GitHubAuthState {
            cli_installed: true,
            authenticated: false,
            username: None,
            error: Some(err),
        },
    };

    let mut guard = auth_cache().lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((Instant::now(), state.clone()));
    state
}

fn extract_username_from_status(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some(idx) = line.find("Logged in to github.com account ") {
            let after = &line[idx + "Logged in to github.com account ".len()..];
            let username = after.split_whitespace().next()?.trim();
            if !username.is_empty() {
                return Some(username.to_string());
            }
        }
        if let Some(idx) = line.find("Logged in to github.com as ") {
            let after = &line[idx + "Logged in to github.com as ".len()..];
            let username = after.split_whitespace().next()?.trim();
            if !username.is_empty() {
                return Some(username.to_string());
            }
        }
    }
    None
}

fn fetch_viewer_login() -> Option<String> {
    let res = run_command(
        "gh",
        &["api", "user", "--jq", ".login"],
        None,
        GH_ENV,
        Duration::from_secs(6),
    )
    .ok()?;
    if res.is_success() {
        let login = res.stdout.trim();
        if !login.is_empty() {
            return Some(login.to_string());
        }
    }
    None
}

pub fn start_github_login() -> Result<GitHubAuthState, String> {
    start_github_login_streaming(None, |_| {})
}

pub fn start_github_login_streaming<F>(
    cancel: Option<&AtomicBool>,
    on_line: F,
) -> Result<GitHubAuthState, String>
where
    F: FnMut(&str),
{
    let res = run_command_streaming_cancellable(
        "gh",
        &[
            "auth",
            "login",
            "--hostname",
            "github.com",
            "--web",
            "--clipboard",
            "--git-protocol",
            "https",
            "--skip-ssh-key",
        ],
        Some("\n"),
        &[],
        Duration::from_secs(120),
        cancel,
        true,
        on_line,
    )?;
    let status = check_auth_status_uncached();
    if !status.authenticated && !res.is_success() {
        let msg = first_non_empty(&res.stderr, &res.stdout);
        return Err(if msg.is_empty() {
            "GitHub CLI authentication did not complete.".to_string()
        } else {
            msg
        });
    }
    Ok(status)
}

pub fn list_review_requests() -> Result<Vec<GitHubPullRequestSummary>, String> {
    let query = r#"
query ReviewInbox {
  viewer {
    login
  }
  search(type: ISSUE, first: 50, query: "is:pr is:open review-requested:@me sort:updated-desc") {
    nodes {
      ... on PullRequest {
        id
        number
        title
        url
        updatedAt
        isDraft
        author {
          login
        }
        repository {
          nameWithOwner
        }
        reviewRequests(first: 100) {
          nodes {
            requestedReviewer {
              __typename
              ... on User {
                login
              }
              ... on Team {
                name
                slug
                organization {
                  login
                }
              }
            }
          }
        }
      }
    }
  }
}
"#;

    let res = run_command(
        "gh",
        &["api", "graphql", "-f", &format!("query={query}")],
        None,
        GH_ENV,
        Duration::from_secs(20),
    );

    if let Ok(res) = res
        && res.is_success()
        && let Ok(items) = parse_review_inbox_graphql(&res.stdout)
    {
        return Ok(items);
    }

    // Fallback to `gh search prs`
    search_pull_requests_with_args(&[
        "search",
        "prs",
        "--review-requested=@me",
        "--state=open",
        "--limit",
        "50",
        "--json",
        "id,number,title,url,updatedAt,isDraft,author,repository",
    ])
}

pub fn parse_review_inbox_graphql(raw_json: &str) -> Result<Vec<GitHubPullRequestSummary>, String> {
    let root: Value = serde_json::from_str(raw_json)
        .map_err(|e| format!("Failed to parse GraphQL inbox JSON: {e}"))?;
    let data = root
        .get("data")
        .ok_or_else(|| "Missing `data` in GraphQL response".to_string())?;
    let viewer_login = data
        .get("viewer")
        .and_then(|v| v.get("login"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let nodes = data
        .get("search")
        .and_then(|s| s.get("nodes"))
        .and_then(|n| n.as_array())
        .ok_or_else(|| "Missing `search.nodes` in GraphQL response".to_string())?;

    let mut out = Vec::new();
    for node in nodes {
        let Some(number) = node.get("number").and_then(|v| v.as_u64()) else {
            continue;
        };
        let repo = node
            .get("repository")
            .and_then(|r| r.get("nameWithOwner"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if repo.is_empty() {
            continue;
        }
        let id = node
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{repo}#{number}"));
        let title = node
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Untitled PR")
            .to_string();
        let url = node
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let updated_at = node
            .get("updatedAt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let is_draft = node
            .get("isDraft")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let author = node
            .get("author")
            .and_then(|a| a.get("login"))
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();

        let mut is_direct = false;
        let mut has_team = false;
        let mut requested_reviewers = Vec::new();
        if let Some(req_nodes) = node
            .get("reviewRequests")
            .and_then(|r| r.get("nodes"))
            .and_then(|n| n.as_array())
        {
            for req in req_nodes {
                let Some(reviewer) = req.get("requestedReviewer") else {
                    continue;
                };
                let typename = reviewer
                    .get("__typename")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if typename == "User" {
                    let login = reviewer
                        .get("login")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if !login.is_empty() && !requested_reviewers.iter().any(|r| r == login) {
                        requested_reviewers.push(login.to_string());
                    }
                    if !viewer_login.is_empty() && login.to_ascii_lowercase() == viewer_login {
                        is_direct = true;
                    }
                } else if typename == "Team" {
                    has_team = true;
                    let team = reviewer
                        .get("slug")
                        .or_else(|| reviewer.get("name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if !team.is_empty() && !requested_reviewers.iter().any(|r| r == team) {
                        requested_reviewers.push(team.to_string());
                    }
                }
            }
        }

        let review_request_type = if is_direct || !has_team {
            ReviewRequestType::Direct
        } else {
            ReviewRequestType::Team
        };

        out.push(GitHubPullRequestSummary {
            id,
            number,
            title,
            repo,
            author,
            url,
            updated_at,
            is_draft,
            review_request_type,
            requested_reviewers,
        });
    }

    Ok(out)
}

pub fn search_pull_requests(
    query: &str,
    mode: SearchMode,
) -> Result<Vec<GitHubPullRequestSummary>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    if let Some(parsed) = parse_pull_request_query(trimmed) {
        let details = get_pull_request_details(&parsed.repo, parsed.number)?;
        let requested_reviewers = details
            .review_requests
            .iter()
            .map(|r| r.login.clone())
            .collect();
        let summary = GitHubPullRequestSummary {
            id: details.pr_key(),
            number: details.pull_request_number,
            title: details.title.clone(),
            repo: details.repo.clone(),
            author: details.author.clone(),
            url: details.url.clone(),
            updated_at: now_iso_timestamp(),
            is_draft: details.is_draft,
            review_request_type: ReviewRequestType::Direct,
            requested_reviewers,
        };
        let _ = PullRequestCache::default().save_details(&details);
        return Ok(vec![summary]);
    }

    let mut args = vec![
        "search".to_string(),
        "prs".to_string(),
        "--state=open".to_string(),
        "--limit".to_string(),
        "40".to_string(),
        "--json".to_string(),
        "id,number,title,url,updatedAt,isDraft,author,repository".to_string(),
    ];

    match mode {
        SearchMode::Smart => {
            if let Some((owner, repo)) = trimmed.split_once('/')
                && !trimmed.contains(char::is_whitespace)
                && is_valid_slug(owner)
                && is_valid_slug(repo)
            {
                args.push(format!("--repo={trimmed}"));
            } else {
                args.push(trimmed.to_string());
            }
        }
        SearchMode::Repo => {
            if trimmed.contains('/') {
                args.push(format!("--repo={trimmed}"));
            } else {
                args.push(format!("org:{trimmed}"));
            }
        }
        SearchMode::Author => {
            let clean = trimmed.trim_start_matches('@');
            args.push(format!("--author={clean}"));
        }
        SearchMode::Title => {
            args.push("--match=title".to_string());
            args.push(trimmed.to_string());
        }
        SearchMode::ReviewRequested => {
            let clean = trimmed.trim_start_matches('@');
            args.push(format!("--review-requested={clean}"));
        }
    }

    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    search_pull_requests_with_args(&arg_refs)
}

fn search_pull_requests_with_args(args: &[&str]) -> Result<Vec<GitHubPullRequestSummary>, String> {
    let res = run_command("gh", args, None, GH_ENV, Duration::from_secs(20))?;
    if !res.is_success() {
        return Err(first_non_empty(&res.stderr, &res.stdout));
    }

    let items: Vec<Value> = serde_json::from_str(&res.stdout)
        .map_err(|e| format!("Failed to parse `gh search prs` JSON: {e}"))?;

    let mut out = Vec::new();
    for item in items {
        let Some(number) = item.get("number").and_then(|v| v.as_u64()) else {
            continue;
        };
        let repo = item
            .get("repository")
            .and_then(|r| r.get("nameWithOwner"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if repo.is_empty() {
            continue;
        }
        let id = item
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{repo}#{number}"));
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Untitled PR")
            .to_string();
        let url = item
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let updated_at = item
            .get("updatedAt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let is_draft = item
            .get("isDraft")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let author = item
            .get("author")
            .and_then(|a| a.get("login"))
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();

        out.push(GitHubPullRequestSummary {
            id,
            number,
            title,
            repo,
            author,
            url,
            updated_at,
            is_draft,
            review_request_type: ReviewRequestType::Direct,
            requested_reviewers: Vec::new(),
        });
    }

    Ok(out)
}

pub fn get_pull_request_for_review(
    repo: &str,
    pull_request_number: u64,
    force_refresh: bool,
) -> Result<GitHubPullRequestDetails, String> {
    let cache = PullRequestCache::default();
    if !force_refresh
        && let Some(mut cached) = cache.get_details(repo, pull_request_number)
        && (!cached.diff.is_empty() || cached.changed_files_count == 0)
    {
        cached.body = rewrite_github_asset_urls(&cached.body, repo, &cached.head_ref_name);
        return Ok(cached);
    }

    let (details_res, diff_res) = std::thread::scope(|scope| {
        let h_det = scope.spawn(|| get_pull_request_details(repo, pull_request_number));
        let h_diff = scope.spawn(|| get_pull_request_diff_with_fallback(repo, pull_request_number));
        (
            h_det
                .join()
                .unwrap_or_else(|_| Err("Failed to join PR details task.".to_string())),
            h_diff
                .join()
                .unwrap_or_else(|_| (String::new(), Some("Failed to join PR diff task.".to_string()))),
        )
    });

    let mut details = details_res?;

    let (diff, diff_error) = if !force_refresh
        && diff_res.0.is_empty()
        && !details.head_sha.is_empty()
        && let Some(cached_diff) = cache.get_diff(repo, pull_request_number, &details.head_sha)
    {
        (cached_diff, None)
    } else {
        diff_res
    };

    details.diff = diff;
    details.diff_error = diff_error;
    let _ = cache.save_details(&details);
    Ok(details)
}

pub fn get_pull_request_diff_with_fallback(
    repo: &str,
    pull_request_number: u64,
) -> (String, Option<String>) {
    get_pull_request_diff_with_fallback_cancellable(repo, pull_request_number, None)
}

pub fn get_pull_request_diff_with_fallback_cancellable(
    repo: &str,
    pull_request_number: u64,
    cancel: Option<&AtomicBool>,
) -> (String, Option<String>) {
    match get_pull_request_diff_cancellable(repo, pull_request_number, cancel) {
        Ok(diff) => (diff, None),
        Err(primary_err) => {
            if cancel.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
                return (String::new(), Some(primary_err));
            }
            if let Ok(Some(reconstructed)) =
                fetch_paginated_pr_files_diff_cancellable(repo, pull_request_number, cancel)
            {
                let note = Some(format!(
                    "GitHub full diff endpoint failed ({primary_err}); loaded available per-file patches via Pull Request Files API."
                ));
                (reconstructed, note)
            } else {
                (String::new(), Some(primary_err))
            }
        }
    }
}

pub fn build_unified_diff_from_pr_files_json(raw_json: &str) -> Result<Option<String>, String> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let mut files: Vec<Value> = Vec::new();
    if let Ok(arr) = serde_json::from_str::<Vec<Value>>(trimmed) {
        files.extend(arr);
    } else {
        // `gh api --paginate` concatenates multiple JSON arrays back to back (`[...][...]`).
        let de = serde_json::Deserializer::from_str(trimmed).into_iter::<Vec<Value>>();
        for page in de {
            let arr = page.map_err(|e| format!("Failed to parse paginated PR files JSON: {e}"))?;
            files.extend(arr);
        }
    }

    let mut chunks = Vec::new();
    for file in files {
        let Some(filename) = file.get("filename").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(patch) = file
            .get("patch")
            .and_then(|v| v.as_str())
            .filter(|p| !p.trim().is_empty())
        else {
            continue;
        };
        let prev = file
            .get("previous_filename")
            .and_then(|v| v.as_str())
            .unwrap_or(filename);
        let status = file
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("modified");

        let (a_header, b_header) = match status {
            "added" => ("/dev/null".to_string(), format!("b/{filename}")),
            "removed" => (format!("a/{prev}"), "/dev/null".to_string()),
            _ => (format!("a/{prev}"), format!("b/{filename}")),
        };

        let mut block = format!("diff --git a/{prev} b/{filename}\n--- {a_header}\n+++ {b_header}\n{patch}");
        if !block.ends_with('\n') {
            block.push('\n');
        }
        chunks.push(block);
    }

    if chunks.is_empty() {
        Ok(None)
    } else {
        Ok(Some(chunks.join("")))
    }
}

fn fetch_paginated_pr_files_diff_cancellable(
    repo: &str,
    pull_request_number: u64,
    cancel: Option<&AtomicBool>,
) -> Result<Option<String>, String> {
    let endpoint = format!("repos/{repo}/pulls/{pull_request_number}/files?per_page=100");
    let res = run_command_cancellable(
        "gh",
        &["api", "--paginate", &endpoint],
        None,
        GH_ENV,
        Duration::from_secs(45),
        cancel,
    )?;
    if !res.is_success() {
        return Err(first_non_empty(&res.stderr, &res.stdout));
    }
    build_unified_diff_from_pr_files_json(&res.stdout)
}

pub fn get_pull_request_details(
    repo: &str,
    pull_request_number: u64,
) -> Result<GitHubPullRequestDetails, String> {
    get_pull_request_details_cancellable(repo, pull_request_number, None)
}

pub fn get_pull_request_details_cancellable(
    repo: &str,
    pull_request_number: u64,
    cancel: Option<&AtomicBool>,
) -> Result<GitHubPullRequestDetails, String> {
    if let Some((owner, name)) = repo.split_once('/')
        && let Ok(details) =
            fetch_pull_request_details_graphql(repo, owner, name, pull_request_number, cancel)
    {
        return Ok(details);
    }

    if cancel.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
        return Err("Command cancelled.".to_string());
    }

    let (details_res, threads_res) = std::thread::scope(|scope| {
        let h_view =
            scope.spawn(|| get_pull_request_details_base(repo, pull_request_number, cancel));
        let h_threads = scope.spawn(|| {
            fetch_review_threads(repo, pull_request_number, cancel).unwrap_or_default()
        });
        (
            h_view
                .join()
                .unwrap_or_else(|_| Err("Failed to join PR details task.".to_string())),
            h_threads.join().unwrap_or_default(),
        )
    });
    let mut details = details_res?;
    details.review_threads = threads_res;
    Ok(details)
}

fn fetch_pull_request_details_graphql(
    repo: &str,
    owner: &str,
    name: &str,
    pull_request_number: u64,
    cancel: Option<&AtomicBool>,
) -> Result<GitHubPullRequestDetails, String> {
    let query = r#"
query PullRequestFullDetails($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      number
      title
      author {
        login
      }
      url
      body
      state
      isDraft
      headRefOid
      headRefName
      baseRefName
      changedFiles
      additions
      deletions
      reviewDecision
      files(first: 100) {
        pageInfo {
          hasNextPage
          endCursor
        }
        nodes {
          path
          additions
          deletions
        }
      }
      reviews(last: 100) {
        nodes {
          author {
            login
          }
          state
          body
          submittedAt
        }
      }
      reviewRequests(first: 100) {
        nodes {
          requestedReviewer {
            __typename
            ... on User {
              login
            }
            ... on Team {
              slug
              name
            }
          }
        }
      }
      reviewThreads(first: 100) {
        nodes {
          id
          path
          line
          originalLine
          isResolved
          isOutdated
          comments(last: 20) {
            nodes {
              author {
                login
              }
              body
              createdAt
              url
            }
          }
        }
      }
      comments(last: 100) {
        nodes {
          author {
            login
          }
          body
          createdAt
          url
        }
      }
    }
  }
}
"#;
    let num_arg = format!("number={pull_request_number}");
    let res = run_command_cancellable(
        "gh",
        &[
            "api",
            "graphql",
            "-f",
            &format!("query={query}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
            "-F",
            &num_arg,
        ],
        None,
        GH_ENV,
        Duration::from_secs(20),
        cancel,
    )?;

    if !res.is_success() {
        return Err(first_non_empty(&res.stderr, &res.stdout));
    }

    let mut details = parse_pull_request_details_graphql(repo, pull_request_number, &res.stdout)?;

    // Paginate remaining changed files for large PRs (>100 files) so publication validation
    // sees every modified file in the pull request.
    let mut cursor = extract_files_next_cursor(&res.stdout);
    let mut pages = 0usize;
    while let Some(after) = cursor.take() {
        if pages >= 30 || cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            break;
        }
        pages += 1;
        let files_query = r#"
query($owner: String!, $name: String!, $number: Int!, $after: String!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      files(first: 100, after: $after) {
        pageInfo {
          hasNextPage
          endCursor
        }
        nodes {
          path
          additions
          deletions
        }
      }
    }
  }
}
"#;
        let page_res = run_command_cancellable(
            "gh",
            &[
                "api",
                "graphql",
                "-f",
                &format!("query={files_query}"),
                "-f",
                &format!("owner={owner}"),
                "-f",
                &format!("name={name}"),
                "-F",
                &num_arg,
                "-f",
                &format!("after={after}"),
            ],
            None,
            GH_ENV,
            Duration::from_secs(20),
            cancel,
        )?;
        if !page_res.is_success() {
            break;
        }
        if let Ok(root) = serde_json::from_str::<Value>(&page_res.stdout)
            && let Some(files_conn) = root
                .get("data")
                .and_then(|d| d.get("repository"))
                .and_then(|r| r.get("pullRequest"))
                .and_then(|p| p.get("files"))
        {
            if let Some(nodes) = files_conn.get("nodes").and_then(|n| n.as_array()) {
                for f in nodes {
                    let path = f
                        .get("path")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    if path.is_empty() || details.files.iter().any(|e| e.path == path) {
                        continue;
                    }
                    details.files.push(ChangedFile {
                        path,
                        additions: f.get("additions").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                        deletions: f.get("deletions").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                    });
                }
            }
            cursor = extract_files_next_cursor_from_conn(files_conn);
        }
    }

    Ok(details)
}

fn extract_files_next_cursor(raw_json: &str) -> Option<String> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    let conn = root
        .get("data")?
        .get("repository")?
        .get("pullRequest")?
        .get("files")?;
    extract_files_next_cursor_from_conn(conn)
}

fn extract_files_next_cursor_from_conn(conn: &Value) -> Option<String> {
    let page_info = conn.get("pageInfo")?;
    if page_info.get("hasNextPage").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }
    page_info
        .get("endCursor")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn parse_pull_request_details_graphql(
    repo: &str,
    pull_request_number: u64,
    raw_json: &str,
) -> Result<GitHubPullRequestDetails, String> {
    let root: Value = serde_json::from_str(raw_json)
        .map_err(|e| format!("Failed to parse GraphQL PR details JSON: {e}"))?;
    let v = root
        .get("data")
        .and_then(|d| d.get("repository"))
        .and_then(|r| r.get("pullRequest"))
        .filter(|p| !p.is_null())
        .ok_or_else(|| "Pull request not found in GraphQL response.".to_string())?;

    let mut details = parse_pull_request_details_value(repo, pull_request_number, v);
    if let Some(t_nodes) = v
        .get("reviewThreads")
        .and_then(|t| t.get("nodes"))
        .and_then(|n| n.as_array())
    {
        details.review_threads = parse_review_thread_nodes(t_nodes);
    }
    Ok(details)
}

fn get_pull_request_details_base(
    repo: &str,
    pull_request_number: u64,
    cancel: Option<&AtomicBool>,
) -> Result<GitHubPullRequestDetails, String> {
    let num_str = pull_request_number.to_string();
    let res = run_command_cancellable(
        "gh",
        &[
            "pr",
            "view",
            &num_str,
            "--repo",
            repo,
            "--json",
            "title,author,url,body,state,isDraft,headRefOid,headRefName,baseRefName,changedFiles,additions,deletions,files,number,reviewDecision,reviewRequests,reviews,comments",
        ],
        None,
        GH_ENV,
        Duration::from_secs(20),
        cancel,
    )?;

    if !res.is_success() {
        return Err(first_non_empty(&res.stderr, &res.stdout));
    }

    let v: Value = serde_json::from_str(&res.stdout)
        .map_err(|e| format!("Failed to parse `gh pr view` JSON: {e}"))?;

    Ok(parse_pull_request_details_value(repo, pull_request_number, &v))
}

fn parse_pull_request_details_value(
    repo: &str,
    pull_request_number: u64,
    v: &Value,
) -> GitHubPullRequestDetails {
    let title = v
        .get("title")
        .and_then(|x| x.as_str())
        .unwrap_or("Untitled PR")
        .to_string();
    let author = v
        .get("author")
        .and_then(|a| a.get("login"))
        .and_then(|x| x.as_str())
        .unwrap_or("unknown")
        .to_string();
    let url = v
        .get("url")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let raw_body = v
        .get("body")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let state = v
        .get("state")
        .and_then(|x| x.as_str())
        .unwrap_or("OPEN")
        .to_string();
    let is_draft = v
        .get("isDraft")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let head_sha = v
        .get("headRefOid")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let head_ref_name = v
        .get("headRefName")
        .and_then(|x| x.as_str())
        .unwrap_or("HEAD")
        .to_string();
    let base_ref_name = v
        .get("baseRefName")
        .and_then(|x| x.as_str())
        .unwrap_or("main")
        .to_string();
    let changed_files_count = v
        .get("changedFiles")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as usize;
    let additions = v.get("additions").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let deletions = v.get("deletions").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let review_decision = v
        .get("reviewDecision")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut files = Vec::new();
    let file_arr = v
        .get("files")
        .and_then(|x| x.as_array().or_else(|| x.get("nodes").and_then(|n| n.as_array())));
    if let Some(arr) = file_arr {
        for f in arr {
            let path = f
                .get("path")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if path.is_empty() {
                continue;
            }
            let f_add = f.get("additions").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let f_del = f.get("deletions").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            files.push(ChangedFile {
                path,
                additions: f_add,
                deletions: f_del,
            });
        }
    }

    let mut reviews = Vec::new();
    let review_arr = v
        .get("reviews")
        .and_then(|x| x.as_array().or_else(|| x.get("nodes").and_then(|n| n.as_array())));
    if let Some(arr) = review_arr {
        for r in arr {
            let r_author = r
                .get("author")
                .and_then(|a| a.get("login"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let r_state = r
                .get("state")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if r_author.is_empty() || r_state.is_empty() {
                continue;
            }
            let r_body = r
                .get("body")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let submitted_at = r
                .get("submittedAt")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            reviews.push(GitHubPullRequestReview {
                author: r_author,
                state: r_state,
                body: r_body,
                submitted_at,
            });
        }
    }

    let mut review_requests = Vec::new();
    let req_arr = v
        .get("reviewRequests")
        .and_then(|x| x.as_array().or_else(|| x.get("nodes").and_then(|n| n.as_array())));
    if let Some(arr) = req_arr {
        for raw_req in arr {
            let req = raw_req.get("requestedReviewer").unwrap_or(raw_req);
            if req.is_null() {
                continue;
            }
            let typename = req
                .get("__typename")
                .and_then(|x| x.as_str())
                .unwrap_or_else(|| {
                    if req.get("slug").is_some() && req.get("login").is_none() {
                        "Team"
                    } else {
                        "User"
                    }
                });
            if typename == "Team" {
                let slug = req
                    .get("slug")
                    .or_else(|| req.get("name"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if !slug.is_empty() {
                    review_requests.push(GitHubPullRequestReviewRequest {
                        login: slug,
                        kind: "team".to_string(),
                    });
                }
            } else {
                let login = req
                    .get("login")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if !login.is_empty() {
                    review_requests.push(GitHubPullRequestReviewRequest {
                        login,
                        kind: "user".to_string(),
                    });
                }
            }
        }
    }

    let mut comments = Vec::new();
    let comment_arr = v
        .get("comments")
        .and_then(|x| x.as_array().or_else(|| x.get("nodes").and_then(|n| n.as_array())));
    if let Some(arr) = comment_arr {
        for c in arr {
            let c_body = c
                .get("body")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            if c_body.is_empty() {
                continue;
            }
            let c_author = c
                .get("author")
                .and_then(|a| a.get("login"))
                .and_then(|x| x.as_str())
                .unwrap_or("unknown")
                .to_string();
            let created_at = c
                .get("createdAt")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let c_url = c
                .get("url")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            comments.push(GitHubThreadComment {
                author: c_author,
                body: c_body,
                created_at,
                url: c_url,
            });
        }
    }

    let body = rewrite_github_asset_urls(&raw_body, repo, &head_ref_name);

    GitHubPullRequestDetails {
        repo: repo.to_string(),
        pull_request_number,
        title,
        author,
        url,
        body,
        state,
        is_draft,
        head_sha,
        head_ref_name,
        base_ref_name,
        changed_files_count: if changed_files_count > 0 {
            changed_files_count
        } else {
            files.len()
        },
        additions,
        deletions,
        review_decision,
        reviews,
        review_requests,
        review_threads: Vec::new(),
        comments,
        files,
        diff: String::new(),
        diff_error: None,
    }
}

fn fetch_review_threads(
    repo: &str,
    pull_request_number: u64,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<GitHubPullRequestReviewThread>, String> {
    let Some((owner, name)) = repo.split_once('/') else {
        return Ok(Vec::new());
    };
    let query = r#"
query PullRequestThreads($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      reviewThreads(first: 100) {
        nodes {
          id
          path
          line
          originalLine
          isResolved
          isOutdated
          comments(last: 20) {
            nodes {
              author {
                login
              }
              body
              createdAt
              url
            }
          }
        }
      }
    }
  }
}
"#;
    let num_arg = format!("number={pull_request_number}");
    let res = run_command_cancellable(
        "gh",
        &[
            "api",
            "graphql",
            "-f",
            &format!("query={query}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
            "-F",
            &num_arg,
        ],
        None,
        GH_ENV,
        Duration::from_secs(15),
        cancel,
    )?;

    if !res.is_success() {
        return Ok(Vec::new());
    }

    let root: Value = serde_json::from_str(&res.stdout).map_err(|e| e.to_string())?;
    let Some(nodes) = root
        .get("data")
        .and_then(|d| d.get("repository"))
        .and_then(|r| r.get("pullRequest"))
        .and_then(|p| p.get("reviewThreads"))
        .and_then(|t| t.get("nodes"))
        .and_then(|n| n.as_array())
    else {
        return Ok(Vec::new());
    };

    Ok(parse_review_thread_nodes(nodes))
}

fn parse_review_thread_nodes(nodes: &[Value]) -> Vec<GitHubPullRequestReviewThread> {
    let mut threads = Vec::new();
    for node in nodes {
        let id = node
            .get("id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let path = node
            .get("path")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let line = node
            .get("line")
            .and_then(|x| x.as_u64())
            .or_else(|| node.get("originalLine").and_then(|x| x.as_u64()))
            .map(|n| n as u32);
        let is_resolved = node
            .get("isResolved")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        let is_outdated = node
            .get("isOutdated")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);

        let mut comments = Vec::new();
        if let Some(c_nodes) = node
            .get("comments")
            .and_then(|c| c.get("nodes"))
            .and_then(|n| n.as_array())
        {
            for c in c_nodes {
                let author = c
                    .get("author")
                    .and_then(|a| a.get("login"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("ghost")
                    .to_string();
                let body = c
                    .get("body")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let created_at = c
                    .get("createdAt")
                    .and_then(|x| x.as_str())
                    .map(str::to_string);
                let url = c.get("url").and_then(|x| x.as_str()).map(str::to_string);
                comments.push(GitHubThreadComment {
                    author,
                    body,
                    created_at,
                    url,
                });
            }
        }

        threads.push(GitHubPullRequestReviewThread {
            id,
            path,
            line,
            is_resolved,
            is_outdated,
            comments,
        });
    }

    threads
}

pub fn get_pull_request_diff(repo: &str, pull_request_number: u64) -> Result<String, String> {
    get_pull_request_diff_cancellable(repo, pull_request_number, None)
}

pub fn get_pull_request_diff_cancellable(
    repo: &str,
    pull_request_number: u64,
    cancel: Option<&AtomicBool>,
) -> Result<String, String> {
    let num_str = pull_request_number.to_string();
    let res = run_command_cancellable(
        "gh",
        &[
            "pr",
            "diff",
            &num_str,
            "--repo",
            repo,
            "--color=never",
        ],
        None,
        GH_ENV,
        Duration::from_secs(30),
        cancel,
    )?;
    if !res.is_success() {
        return Err(first_non_empty(&res.stderr, &res.stdout));
    }
    Ok(res.stdout)
}

// ---------------------------------------------------------------------------
// Publishing Inline Comments & Submitting Reviews
// ---------------------------------------------------------------------------

pub fn publish_inline_comment(
    repo: &str,
    pull_request_number: u64,
    head_sha: &str,
    file_path: &str,
    line_start: Option<u32>,
    line_end: Option<u32>,
    body: &str,
) -> Result<Option<String>, String> {
    let trimmed_body = sanitize_review_text(body);
    if trimmed_body.is_empty() {
        return Err("Comment body cannot be empty.".to_string());
    }
    let start = line_start.or(line_end).ok_or_else(|| {
        "Cannot publish inline comment without a target line number.".to_string()
    })?;
    let target_line = match line_end {
        Some(end) if end >= start => end,
        _ => start,
    };

    let endpoint = format!("repos/{repo}/pulls/{pull_request_number}/comments");
    let body_arg = format!("body={trimmed_body}");
    let commit_arg = format!("commit_id={head_sha}");
    let path_arg = format!("path={}", file_path.trim());
    let line_arg = format!("line={target_line}");
    let start_line_arg = format!("start_line={start}");

    let mut args = vec![
        "api",
        &endpoint,
        "-f",
        &body_arg,
        "-f",
        &commit_arg,
        "-f",
        &path_arg,
        "-F",
        &line_arg,
        "-f",
        "side=RIGHT",
    ];
    if target_line > start {
        args.push("-F");
        args.push(&start_line_arg);
        args.push("-f");
        args.push("start_side=RIGHT");
    }

    let res = run_command("gh", &args, None, GH_ENV, Duration::from_secs(15))?;
    if !res.is_success() {
        return Err(first_non_empty(&res.stderr, &res.stdout));
    }

    let comment_url = serde_json::from_str::<Value>(&res.stdout)
        .ok()
        .and_then(|v| {
            v.get("html_url")
                .and_then(|u| u.as_str())
                .map(str::to_string)
        });
    Ok(comment_url)
}

pub fn publish_finding(
    details: &GitHubPullRequestDetails,
    finding: &ReviewFinding,
    custom_body: Option<&str>,
) -> Result<ReviewFindingPublication, String> {
    if details.head_sha.trim().is_empty() {
        return Err("Missing PR head SHA; refresh PR details and try again.".to_string());
    }

    let latest = get_pull_request_details(&details.repo, details.pull_request_number)?;
    if !latest.head_sha.trim().is_empty() && latest.head_sha != details.head_sha {
        return Err(format!(
            "PR has moved to commit {} (reviewed {}). Refresh and regenerate before publishing.",
            latest.short_head_sha(),
            details.short_head_sha()
        ));
    }

    if !latest.files.is_empty()
        && !latest
            .files
            .iter()
            .any(|f| crate::state::paths_match(&f.path, &finding.file_path))
    {
        return Err(format!(
            "Cannot publish comment: `{}` is not in this PR's changed files.",
            finding.file_path
        ));
    }

    let formatted = match custom_body {
        Some(text) if !text.trim().is_empty() => {
            let mut copy = finding.clone();
            copy.suggested_comment_body = Some(text.to_string());
            format_finding_comment_body(&copy)
        }
        _ => format_finding_comment_body(finding),
    };

    if let Some(target_line) = finding.target_line().or(finding.line_start) {
        let candidate_key =
            crate::policy::get_review_comment_key(&finding.file_path, target_line, &formatted);
        for thread in &latest.review_threads {
            if let (Some(path), Some(line)) = (thread.path.as_deref(), thread.line) {
                for c in &thread.comments {
                    if crate::policy::get_review_comment_key(path, line, &c.body) == candidate_key {
                        return Ok(ReviewFindingPublication {
                            state: "published".to_string(),
                            published_at: c.created_at.clone().or_else(|| Some(now_iso_timestamp())),
                            comment_url: c.url.clone(),
                        });
                    }
                }
            }
        }
    }

    let comment_url = publish_inline_comment(
        &details.repo,
        details.pull_request_number,
        &latest.head_sha,
        &finding.file_path,
        finding.line_start,
        finding.line_end,
        &formatted,
    )?;

    Ok(ReviewFindingPublication {
        state: "published".to_string(),
        published_at: Some(now_iso_timestamp()),
        comment_url,
    })
}

pub struct SubmitReviewOutcome {
    pub newly_published: Vec<(String, ReviewFindingPublication)>,
    pub refreshed_details: Option<GitHubPullRequestDetails>,
}

pub fn submit_review(
    details: &GitHubPullRequestDetails,
    event: ReviewSubmitEvent,
    body: Option<&str>,
    findings: &[ReviewFinding],
) -> Result<SubmitReviewOutcome, String> {
    let clean_body = body.map(sanitize_review_text).unwrap_or_default();
    let latest = get_pull_request_details(&details.repo, details.pull_request_number)?;
    if !details.head_sha.trim().is_empty()
        && !latest.head_sha.trim().is_empty()
        && latest.head_sha != details.head_sha
    {
        return Err(format!(
            "PR has new commits ({} -> {}). Refresh and regenerate the AI review before submitting.",
            details.short_head_sha(),
            latest.short_head_sha()
        ));
    }

    match event {
        ReviewSubmitEvent::Approve => {
            let num_str = details.pull_request_number.to_string();
            let mut args = vec![
                "pr",
                "review",
                &num_str,
                "--repo",
                &details.repo,
                "--approve",
            ];
            if !clean_body.is_empty() {
                args.push("--body");
                args.push(&clean_body);
            }
            let res = run_command("gh", &args, None, GH_ENV, Duration::from_secs(20))?;
            if !res.is_success() {
                return Err(first_non_empty(&res.stderr, &res.stdout));
            }
            let refreshed = get_pull_request_details(&details.repo, details.pull_request_number)
                .ok()
                .map(|mut d| {
                    d.diff = details.diff.clone();
                    d.diff_error = details.diff_error.clone();
                    d
                });
            Ok(SubmitReviewOutcome {
                newly_published: Vec::new(),
                refreshed_details: refreshed,
            })
        }
        ReviewSubmitEvent::RequestChanges => {
            let mut existing_keys: HashSet<String> =
                build_thread_comment_keys(&latest.review_threads);

            #[derive(Serialize)]
            struct ReviewDraftComment {
                path: String,
                line: u32,
                side: &'static str,
                #[serde(skip_serializing_if = "Option::is_none")]
                start_line: Option<u32>,
                #[serde(skip_serializing_if = "Option::is_none")]
                start_side: Option<&'static str>,
                body: String,
            }

            #[derive(Serialize)]
            struct SubmitReviewPayload<'a> {
                event: &'static str,
                #[serde(skip_serializing_if = "Option::is_none")]
                body: Option<&'a str>,
                #[serde(skip_serializing_if = "Option::is_none")]
                commit_id: Option<&'a str>,
                #[serde(skip_serializing_if = "Vec::is_empty")]
                comments: Vec<ReviewDraftComment>,
            }

            let mut comments = Vec::new();
            let mut newly_published = Vec::new();
            let now_ts = now_iso_timestamp();

            for f in findings {
                if !is_publishable_finding(f) || f.is_published() {
                    continue;
                }
                if !latest.files.is_empty()
                    && !latest
                        .files
                        .iter()
                        .any(|cf| crate::state::paths_match(&cf.path, &f.file_path))
                {
                    continue;
                }
                if let Some(key) = build_finding_comment_key(f)
                    && !existing_keys.insert(key)
                {
                    continue;
                }
                let Some(start) = f.line_start else {
                    continue;
                };
                let target_line = match f.line_end {
                    Some(end) if end >= start => end,
                    _ => start,
                };
                let c_body = format_finding_comment_body(f);
                if c_body.is_empty() {
                    continue;
                }
                comments.push(ReviewDraftComment {
                    path: f.file_path.trim().to_string(),
                    line: target_line,
                    side: "RIGHT",
                    start_line: if target_line > start {
                        Some(start)
                    } else {
                        None
                    },
                    start_side: if target_line > start {
                        Some("RIGHT")
                    } else {
                        None
                    },
                    body: c_body,
                });
                newly_published.push((
                    f.id.clone(),
                    ReviewFindingPublication {
                        state: "published".to_string(),
                        published_at: Some(now_ts.clone()),
                        comment_url: None,
                    },
                ));
            }

            if clean_body.is_empty() && comments.is_empty() {
                return Err(
                    "Requesting changes requires a review summary or at least one unpublished inline finding."
                        .to_string(),
                );
            }

            let payload = SubmitReviewPayload {
                event: "REQUEST_CHANGES",
                body: if clean_body.is_empty() {
                    None
                } else {
                    Some(&clean_body)
                },
                commit_id: if latest.head_sha.is_empty() {
                    None
                } else {
                    Some(&latest.head_sha)
                },
                comments,
            };

            let input_json = serde_json::to_string(&payload)
                .map_err(|e| format!("Failed to serialize review payload: {e}"))?;
            let endpoint = format!(
                "repos/{}/pulls/{}/reviews",
                details.repo, details.pull_request_number
            );
            let res = run_command(
                "gh",
                &["api", "--method", "POST", &endpoint, "--input", "-"],
                Some(&input_json),
                GH_ENV,
                Duration::from_secs(25),
            )?;
            if !res.is_success() {
                return Err(first_non_empty(&res.stderr, &res.stdout));
            }

            let refreshed = get_pull_request_details(&details.repo, details.pull_request_number)
                .ok()
                .map(|mut d| {
                    d.diff = details.diff.clone();
                    d.diff_error = details.diff_error.clone();
                    d
                });
            Ok(SubmitReviewOutcome {
                newly_published,
                refreshed_details: refreshed,
            })
        }
    }
}

fn first_non_empty(a: &str, b: &str) -> String {
    let a_trim = a.trim();
    if !a_trim.is_empty() {
        return a_trim.to_string();
    }
    b.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_urls_and_shorthand() {
        assert_eq!(
            parse_pull_request_query("https://github.com/anomalyco/rune/pull/128"),
            Some(ParsedPrRef {
                repo: "anomalyco/rune".into(),
                number: 128
            })
        );
        assert_eq!(
            parse_pull_request_query("anomalyco/rune#42"),
            Some(ParsedPrRef {
                repo: "anomalyco/rune".into(),
                number: 42
            })
        );
        assert_eq!(
            parse_pull_request_query("anomalyco/rune 99"),
            Some(ParsedPrRef {
                repo: "anomalyco/rune".into(),
                number: 99
            })
        );
        assert_eq!(parse_pull_request_query("fix login bug"), None);
    }

    #[test]
    fn rewrites_relative_asset_urls_in_markdown() {
        let md = "Screenshot:\n![preview](./docs/screenshot.png)\n<img width=\"400\" src=\"/user-attachments/assets/abc-123\" alt=\"shot\">\nExternal:\n![logo](https://example.com/a.png)";
        let out = rewrite_github_asset_urls(md, "anomalyco/rune", "main");
        assert!(out.contains(
            "![preview](https://raw.githubusercontent.com/anomalyco/rune/main/docs/screenshot.png)"
        ));
        assert!(out.contains("![shot](https://github.com/user-attachments/assets/abc-123)"));
        assert!(out.contains("![logo](https://example.com/a.png)"));
        let urls = extract_markdown_image_urls(&out);
        assert_eq!(urls.len(), 3);
    }

    #[test]
    fn builds_unified_diff_from_paginated_pr_files() {
        let raw = r#"[
          {"filename":"src/a.rs","status":"modified","patch":"@@ -1,2 +1,2 @@\n-old\n+new"}
        ][
          {"filename":"src/b.rs","status":"added","patch":"@@ -0,0 +1 @@\n+hello"}
        ]"#;
        let diff = build_unified_diff_from_pr_files_json(raw).unwrap().unwrap();
        assert!(diff.contains("diff --git a/src/a.rs b/src/a.rs"));
        assert!(diff.contains("diff --git a/src/b.rs b/src/b.rs\n--- /dev/null\n+++ b/src/b.rs"));
    }

    #[test]
    fn parses_graphql_inbox_direct_and_team() {
        let sample = r#"{
          "data": {
            "viewer": { "login": "tiago" },
            "search": {
              "nodes": [
                {
                  "id": "PR_1",
                  "number": 10,
                  "title": "Direct PR",
                  "url": "https://github.com/org/repo/pull/10",
                  "updatedAt": "2026-03-01T10:00:00Z",
                  "isDraft": false,
                  "author": { "login": "alice" },
                  "repository": { "nameWithOwner": "org/repo" },
                  "reviewRequests": {
                    "nodes": [
                      { "requestedReviewer": { "__typename": "User", "login": "Tiago" } }
                    ]
                  }
                },
                {
                  "id": "PR_2",
                  "number": 11,
                  "title": "Team PR",
                  "url": "https://github.com/org/repo/pull/11",
                  "updatedAt": "2026-03-01T11:00:00Z",
                  "isDraft": true,
                  "author": { "login": "bob" },
                  "repository": { "nameWithOwner": "org/repo" },
                  "reviewRequests": {
                    "nodes": [
                      { "requestedReviewer": { "__typename": "Team", "slug": "core" } }
                    ]
                  }
                }
              ]
            }
          }
        }"#;

        let items = parse_review_inbox_graphql(sample).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].review_request_type, ReviewRequestType::Direct);
        assert_eq!(items[1].review_request_type, ReviewRequestType::Team);
        assert!(items[1].is_draft);
    }

    #[test]
    fn parses_graphql_full_pr_details_with_threads() {
        let sample = r#"{
          "data": {
            "repository": {
              "pullRequest": {
                "number": 2245,
                "title": "Fix approval wrapping",
                "author": { "login": "AugustoBendlin" },
                "url": "https://github.com/px-center/px-mobile-motorista/pull/2245",
                "body": "See ![shot](./docs/a.png)",
                "state": "OPEN",
                "isDraft": false,
                "headRefOid": "deadbeef1234",
                "headRefName": "feat/wrap",
                "baseRefName": "main",
                "changedFiles": 1,
                "additions": 10,
                "deletions": 2,
                "reviewDecision": "REVIEW_REQUIRED",
                "files": { "nodes": [{ "path": "src/main.rs", "additions": 10, "deletions": 2 }] },
                "reviews": { "nodes": [{ "author": { "login": "alice" }, "state": "COMMENTED", "submittedAt": "2026-11-16T01:00:00Z" }] },
                "reviewRequests": { "nodes": [{ "requestedReviewer": { "__typename": "Team", "slug": "mobile" } }] },
                "reviewThreads": {
                  "nodes": [{
                    "id": "T1",
                    "path": "src/main.rs",
                    "line": 42,
                    "originalLine": 40,
                    "isResolved": false,
                    "isOutdated": false,
                    "comments": { "nodes": [{ "author": { "login": "bob" }, "body": "Looks good", "createdAt": "2026-11-16T02:00:00Z", "url": "https://github.com/..." }] }
                  }]
                }
              }
            }
          }
        }"#;

        let details = parse_pull_request_details_graphql(
            "px-center/px-mobile-motorista",
            2245,
            sample,
        )
        .unwrap();
        assert_eq!(details.author, "AugustoBendlin");
        assert_eq!(details.head_sha, "deadbeef1234");
        assert_eq!(details.files.len(), 1);
        assert_eq!(details.review_requests[0].login, "mobile");
        assert_eq!(details.review_requests[0].kind, "team");
        assert_eq!(details.review_threads.len(), 1);
        assert_eq!(details.review_threads[0].line, Some(42));
        assert!(details.body.contains("https://raw.githubusercontent.com/px-center/px-mobile-motorista/feat/wrap/docs/a.png"));
    }
}
