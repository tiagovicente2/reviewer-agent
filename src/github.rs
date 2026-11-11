use std::collections::HashSet;
use std::time::Duration;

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
use crate::process::run_command;
use crate::storage::{now_iso_timestamp, PullRequestCache};

const GH_ENV: &[(&str, &str)] = &[("GH_PROMPT_DISABLED", "1")];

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
            if is_valid_slug(owner) && is_valid_slug(repo) {
                if let Ok(number) = num_str.parse::<u64>() {
                    if number > 0 {
                        return Some(ParsedPrRef {
                            repo: format!("{owner}/{repo}"),
                            number,
                        });
                    }
                }
            }
        }
    }

    // Check <owner>/<repo>#<number>
    if let Some((repo_part, num_part)) = trimmed.split_once('#') {
        if let Some((owner, repo)) = repo_part.split_once('/') {
            if is_valid_slug(owner) && is_valid_slug(repo) {
                if let Ok(number) = num_part.trim().parse::<u64>() {
                    if number > 0 {
                        return Some(ParsedPrRef {
                            repo: format!("{owner}/{repo}"),
                            number,
                        });
                    }
                }
            }
        }
    }

    None
}

fn is_valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

pub fn rewrite_github_asset_urls(markdown: &str, repo: &str, head_ref: &str) -> String {
    if markdown.trim().is_empty() || repo.trim().is_empty() {
        return markdown.to_string();
    }
    let branch = if head_ref.trim().is_empty() {
        "HEAD"
    } else {
        head_ref.trim()
    };
    let raw_base = format!("https://raw.githubusercontent.com/{repo}/{branch}/");
    // Rewrite markdown relative image links ![alt](./path) or ![alt](assets/...)
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    while let Some(idx) = rest.find("![") {
        out.push_str(&rest[..idx]);
        let after_bang = &rest[idx..];
        if let Some(close_bracket) = after_bang.find("](") {
            let prefix = &after_bang[..close_bracket + 2];
            let after_paren = &after_bang[close_bracket + 2..];
            if let Some(end_paren) = after_paren.find(')') {
                let target = after_paren[..end_paren].trim();
                out.push_str(prefix);
                if target.starts_with("http://")
                    || target.starts_with("https://")
                    || target.starts_with("data:")
                {
                    out.push_str(target);
                } else {
                    let clean = target
                        .trim_start_matches("./")
                        .trim_start_matches('/');
                    out.push_str(&raw_base);
                    out.push_str(clean);
                }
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

pub fn check_auth_status() -> GitHubAuthState {
    let version = run_command("gh", &["--version"], None, GH_ENV, Duration::from_secs(5));
    if version.is_err() || !version.as_ref().unwrap().is_success() {
        return GitHubAuthState {
            cli_installed: false,
            authenticated: false,
            username: None,
            error: Some(
                "GitHub CLI (`gh`) is not installed or not in PATH. Install it from https://cli.github.com/."
                    .to_string(),
            ),
        };
    }

    let status = run_command(
        "gh",
        &["auth", "status", "--hostname", "github.com"],
        None,
        GH_ENV,
        Duration::from_secs(8),
    );

    match status {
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
    }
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
    let _ = run_command(
        "gh",
        &[
            "auth",
            "login",
            "--hostname",
            "github.com",
            "--web",
            "--git-protocol",
            "https",
        ],
        Some("\n"),
        &[],
        Duration::from_secs(120),
    )?;
    Ok(check_auth_status())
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
        reviewRequests(first: 20) {
          nodes {
            requestedReviewer {
              __typename
              ... on User {
                login
              }
              ... on Team {
                name
                slug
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

    if let Ok(res) = res {
        if res.is_success() {
            if let Ok(items) = parse_review_inbox_graphql(&res.stdout) {
                return Ok(items);
            }
        }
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
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if !viewer_login.is_empty() && login == viewer_login {
                        is_direct = true;
                    }
                } else if typename == "Team" {
                    has_team = true;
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
        return Ok(vec![GitHubPullRequestSummary {
            id: details.pr_key(),
            number: details.pull_request_number,
            title: details.title,
            repo: details.repo,
            author: details.author,
            url: details.url,
            updated_at: now_iso_timestamp(),
            is_draft: details.is_draft,
            review_request_type: ReviewRequestType::Direct,
        }]);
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
            args.push(trimmed.to_string());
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
    if !force_refresh {
        if let Some(mut cached) = cache.get_details(repo, pull_request_number) {
            if cached.diff.is_empty() && !cached.head_sha.is_empty() {
                if let Some(diff) = cache.get_diff(repo, pull_request_number, &cached.head_sha) {
                    cached.diff = diff;
                }
            }
            if !cached.diff.is_empty() {
                return Ok(cached);
            }
        }
    }

    let mut details = get_pull_request_details(repo, pull_request_number)?;
    let diff = if !force_refresh && !details.head_sha.is_empty() {
        if let Some(cached_diff) = cache.get_diff(repo, pull_request_number, &details.head_sha) {
            cached_diff
        } else {
            get_pull_request_diff(repo, pull_request_number).unwrap_or_else(|err| {
                eprintln!("Warning: could not fetch PR diff for {repo}#{pull_request_number}: {err}");
                String::new()
            })
        }
    } else {
        get_pull_request_diff(repo, pull_request_number).unwrap_or_else(|err| {
            eprintln!("Warning: could not fetch PR diff for {repo}#{pull_request_number}: {err}");
            String::new()
        })
    };

    details.diff = diff;
    let _ = cache.save_details(&details);
    Ok(details)
}

pub fn get_pull_request_details(
    repo: &str,
    pull_request_number: u64,
) -> Result<GitHubPullRequestDetails, String> {
    let num_str = pull_request_number.to_string();
    let res = run_command(
        "gh",
        &[
            "pr",
            "view",
            &num_str,
            "--repo",
            repo,
            "--json",
            "title,author,url,body,state,isDraft,headRefOid,headRefName,baseRefName,changedFiles,additions,deletions,files,number,reviewDecision,reviewRequests,reviews",
        ],
        None,
        GH_ENV,
        Duration::from_secs(20),
    )?;

    if !res.is_success() {
        return Err(first_non_empty(&res.stderr, &res.stdout));
    }

    let v: Value = serde_json::from_str(&res.stdout)
        .map_err(|e| format!("Failed to parse `gh pr view` JSON: {e}"))?;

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
    if let Some(arr) = v.get("files").and_then(|x| x.as_array()) {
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
    if let Some(arr) = v.get("reviews").and_then(|x| x.as_array()) {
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
            let submitted_at = r
                .get("submittedAt")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            reviews.push(GitHubPullRequestReview {
                author: r_author,
                state: r_state,
                submitted_at,
            });
        }
    }

    let mut review_requests = Vec::new();
    if let Some(arr) = v.get("reviewRequests").and_then(|x| x.as_array()) {
        for req in arr {
            let typename = req
                .get("__typename")
                .and_then(|x| x.as_str())
                .unwrap_or("User");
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

    let review_threads = fetch_review_threads(repo, pull_request_number).unwrap_or_default();
    let body = rewrite_github_asset_urls(&raw_body, repo, &head_ref_name);

    Ok(GitHubPullRequestDetails {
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
        review_threads,
        files,
        diff: String::new(),
    })
}

fn fetch_review_threads(
    repo: &str,
    pull_request_number: u64,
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
    let res = run_command(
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

    Ok(threads)
}

pub fn get_pull_request_diff(repo: &str, pull_request_number: u64) -> Result<String, String> {
    let num_str = pull_request_number.to_string();
    let res = run_command(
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
    let formatted = match custom_body {
        Some(text) if !text.trim().is_empty() => {
            let mut copy = finding.clone();
            copy.suggested_comment_body = Some(text.to_string());
            format_finding_comment_body(&copy)
        }
        _ => format_finding_comment_body(finding),
    };

    let comment_url = publish_inline_comment(
        &details.repo,
        details.pull_request_number,
        &details.head_sha,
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

pub fn submit_review(
    details: &GitHubPullRequestDetails,
    event: ReviewSubmitEvent,
    body: Option<&str>,
    findings: &[ReviewFinding],
) -> Result<Vec<(String, ReviewFindingPublication)>, String> {
    let clean_body = body.map(sanitize_review_text).unwrap_or_default();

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
            Ok(Vec::new())
        }
        ReviewSubmitEvent::RequestChanges => {
            let mut existing_keys: HashSet<String> =
                build_thread_comment_keys(&details.review_threads);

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
                if let Some(key) = build_finding_comment_key(f) {
                    if !existing_keys.insert(key) {
                        continue;
                    }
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
                commit_id: if details.head_sha.is_empty() {
                    None
                } else {
                    Some(&details.head_sha)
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

            Ok(newly_published)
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
        assert_eq!(parse_pull_request_query("fix login bug"), None);
    }

    #[test]
    fn rewrites_relative_asset_urls_in_markdown() {
        let md = "Screenshot:\n![preview](./docs/screenshot.png)\nExternal:\n![logo](https://example.com/a.png)";
        let out = rewrite_github_asset_urls(md, "anomalyco/rune", "main");
        assert!(out.contains(
            "![preview](https://raw.githubusercontent.com/anomalyco/rune/main/docs/screenshot.png)"
        ));
        assert!(out.contains("![logo](https://example.com/a.png)"));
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
}
