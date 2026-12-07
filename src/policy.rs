//! Review publication deduplication, thread reconciliation, and submission policy enforcement.

use std::collections::{HashMap, HashSet};

use crate::model::{
    DiscardedFinding, GeneratedReview, GitHubPullRequestDetails, GitHubPullRequestReview,
    GitHubPullRequestReviewThread, ReviewFinding, ReviewFindingPublication, ReviewSeverity,
    VerdictRecommendation,
};

pub const MIN_INLINE_CONFIDENCE: f64 = 0.72;

/// Normalizes markdown/comment text by stripping trailing whitespace on each line and collapsing
/// excessive blank lines.
pub fn sanitize_review_text(text: &str) -> String {
    let mut lines = Vec::new();
    let mut blank_run = 0usize;
    for raw_line in text.lines() {
        let trimmed_end = raw_line.trim_end();
        if trimmed_end.is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                lines.push("");
            }
        } else {
            blank_run = 0;
            lines.push(trimmed_end);
        }
    }
    lines.join("\n").trim().to_string()
}

/// Normalized comment deduplication key: `${path}:${line}:${normalized_body}`.
pub fn get_review_comment_key(path: &str, line: u32, body: &str) -> String {
    let clean_path = path.trim().trim_start_matches("./").trim_start_matches('/');
    let normalized_body = body
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    format!("{clean_path}:{line}:{normalized_body}")
}

/// Returns `true` if `fix` looks like drop-in replacement source code suitable for a GitHub
/// ```` ```suggestion ```` block, rather than natural-language prose or Markdown commentary.
pub fn is_valid_code_suggestion(fix: &str) -> bool {
    let trimmed = fix.trim();
    if trimmed.is_empty() || trimmed.contains("```") {
        return false;
    }

    // Markdown prose frequently wraps identifiers in inline backticks (`foo`, `bar`) without
    // template interpolation (`${...}`). Two or more such spans is a strong signal of prose.
    if !trimmed.contains("${") {
        let backtick_count = trimmed.bytes().filter(|&b| b == b'`').count();
        if backtick_count >= 4 && backtick_count % 2 == 0 {
            return false;
        }
    }

    // Reject single-paragraph prose sentences that lack code punctuation.
    let has_code_syntax = trimmed.contains(';')
        || trimmed.contains('{')
        || trimmed.contains('}')
        || trimmed.contains("=>")
        || trimmed.contains("::")
        || trimmed.contains(":=")
        || trimmed.contains(" = ")
        || trimmed.contains("==")
        || trimmed.contains("!=")
        || trimmed.contains("&&")
        || trimmed.contains("||")
        || trimmed.contains("</")
        || trimmed.contains("/>")
        || trimmed.starts_with("let ")
        || trimmed.starts_with("const ")
        || trimmed.starts_with("var ")
        || trimmed.starts_with("return ")
        || trimmed.starts_with("if ")
        || trimmed.starts_with("for ")
        || trimmed.starts_with("while ")
        || trimmed.starts_with("match ")
        || trimmed.starts_with("pub ")
        || trimmed.starts_with("fn ")
        || trimmed.starts_with("def ")
        || trimmed.starts_with("import ")
        || trimmed.starts_with("export ");
    has_code_syntax || trimmed.split_whitespace().count() < 5
}

/// Formats the GitHub inline comment body for a finding, appending a GitHub `suggestion` block if
/// `fix_suggestion` is present and looks like valid drop-in replacement code.
pub fn format_finding_comment_body(finding: &ReviewFinding) -> String {
    let base = sanitize_review_text(finding.comment_body());
    if base.is_empty() {
        return String::new();
    }
    if let Some(fix) = finding
        .fix_suggestion
        .as_deref()
        .map(str::trim_end)
        .filter(|s| is_valid_code_suggestion(s))
        && !base.contains("```suggestion")
    {
        return format!("{base}\n\n```suggestion\n{fix}\n```");
    }
    base
}

pub fn build_finding_comment_key(finding: &ReviewFinding) -> Option<String> {
    let line = finding.target_line().or(finding.line_start)?;
    if line == 0 || finding.file_path.trim().is_empty() {
        return None;
    }
    let body = format_finding_comment_body(finding);
    if body.is_empty() {
        return None;
    }
    Some(get_review_comment_key(&finding.file_path, line, &body))
}

pub fn build_thread_comment_keys(threads: &[GitHubPullRequestReviewThread]) -> HashSet<String> {
    let mut keys = HashSet::new();
    for thread in threads {
        let Some(path) = thread.path.as_deref() else {
            continue;
        };
        let Some(line) = thread.line else {
            continue;
        };
        for comment in &thread.comments {
            keys.insert(get_review_comment_key(path, line, &comment.body));
        }
    }
    keys
}

/// Returns whether a finding has valid file/line coordinates and non-empty body so
/// the reviewer can manually edit or publish it as an inline GitHub PR comment
/// regardless of severity/confidence.
pub fn can_manually_publish_finding(finding: &ReviewFinding) -> bool {
    if finding.file_path.trim().is_empty() {
        return false;
    }
    let Some(start) = finding.line_start else {
        return false;
    };
    if start == 0 {
        return false;
    }
    if let Some(end) = finding.line_end
        && end < start
    {
        return false;
    }
    !finding.comment_body().trim().is_empty()
}

/// Returns whether a finding meets the high-signal threshold to be counted as
/// actionable / bundled automatically.
pub fn is_publishable_finding(finding: &ReviewFinding) -> bool {
    if !can_manually_publish_finding(finding) {
        return false;
    }
    let high_signal_severity = matches!(
        finding.severity,
        ReviewSeverity::Critical | ReviewSeverity::High | ReviewSeverity::Medium
    );
    high_signal_severity && finding.confidence >= MIN_INLINE_CONFIDENCE
}

/// Marks findings as `published` when matching comments already exist on GitHub review threads.
pub fn reconcile_published_findings(
    findings: &[ReviewFinding],
    threads: &[GitHubPullRequestReviewThread],
) -> Vec<ReviewFinding> {
    let mut out = findings.to_vec();
    if threads.is_empty() || out.iter().all(|f| f.is_published()) {
        return out;
    }

    let mut thread_comment_meta: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
    for thread in threads {
        let Some(path) = thread.path.as_deref() else {
            continue;
        };
        let Some(line) = thread.line else {
            continue;
        };
        for comment in &thread.comments {
            let key = get_review_comment_key(path, line, &comment.body);
            thread_comment_meta
                .entry(key)
                .or_insert_with(|| (comment.created_at.clone(), comment.url.clone()));
        }
    }

    if thread_comment_meta.is_empty() {
        return out;
    }

    for finding in &mut out {
        if finding.is_published() {
            continue;
        }
        let Some(line_start) = finding.line_start else {
            continue;
        };
        let target_line = finding.target_line().unwrap_or(line_start);
        let formatted = format_finding_comment_body(finding);
        let raw_body = sanitize_review_text(finding.comment_body());

        let candidates = [
            get_review_comment_key(&finding.file_path, line_start, &formatted),
            get_review_comment_key(&finding.file_path, target_line, &formatted),
            get_review_comment_key(&finding.file_path, line_start, &raw_body),
            get_review_comment_key(&finding.file_path, target_line, &raw_body),
        ];

        if let Some((created_at, url)) = candidates
            .iter()
            .find_map(|key| thread_comment_meta.get(key))
        {
            finding.publication = Some(ReviewFindingPublication {
                state: "published".to_owned(),
                published_at: created_at.clone(),
                comment_url: url.clone(),
            });
        }
    }
    out
}

pub fn get_latest_review_by_author<'a>(
    reviews: &'a [GitHubPullRequestReview],
    username: &str,
) -> Option<&'a GitHubPullRequestReview> {
    let mut latest: Option<&GitHubPullRequestReview> = None;
    for review in reviews {
        if !review.author.eq_ignore_ascii_case(username) {
            continue;
        }
        if let Some(prev) = latest
            && let (Some(prev_ts), Some(cur_ts)) = (&prev.submitted_at, &review.submitted_at)
            && prev_ts > cur_ts
        {
            continue;
        }
        latest = Some(review);
    }
    latest
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewSubmissionPolicy {
    pub can_approve: bool,
    pub can_request_changes: bool,
    pub approve_disabled_reason: Option<String>,
    pub request_changes_disabled_reason: Option<String>,
}

pub struct ReviewSubmissionPolicyInput<'a> {
    pub submitting_review: bool,
    pub current_username: Option<&'a str>,
    pub detail: Option<&'a GitHubPullRequestDetails>,
    pub reviewed_head_sha: Option<&'a str>,
    pub verdict: Option<VerdictRecommendation>,
    pub findings: &'a [ReviewFinding],
    pub body: &'a str,
    pub unpublished_publishable_findings_count: usize,
}

fn shared_submission_blocker(input: &ReviewSubmissionPolicyInput<'_>) -> Option<String> {
    if input.submitting_review {
        return Some("A review submission is already in progress.".to_owned());
    }
    let username = input
        .current_username
        .map(str::trim)
        .filter(|u| !u.is_empty())?;
    let detail = input.detail?;
    if !detail.state.is_empty() && !detail.state.eq_ignore_ascii_case("OPEN") {
        return Some("Reviews can only be submitted to an open pull request.".to_owned());
    }
    if detail.is_draft {
        return Some("Wait until the pull request is ready for review.".to_owned());
    }
    if let Some(reviewed_sha) = input.reviewed_head_sha.map(str::trim).filter(|s| !s.is_empty())
        && !detail.head_sha.trim().is_empty()
        && reviewed_sha != detail.head_sha.trim()
    {
        return Some(
            "Regenerate the review for the latest commit before submitting.".to_owned(),
        );
    }
    if !detail.author.trim().is_empty() && username.eq_ignore_ascii_case(detail.author.trim()) {
        return Some("You cannot submit a formal review on your own pull request.".to_owned());
    }
    None
}

pub fn get_review_submission_policy(
    input: ReviewSubmissionPolicyInput<'_>,
) -> ReviewSubmissionPolicy {
    if input
        .current_username
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .is_none()
    {
        let reason = Some("Connect GitHub CLI before submitting a review.".to_owned());
        return ReviewSubmissionPolicy {
            can_approve: false,
            can_request_changes: false,
            approve_disabled_reason: reason.clone(),
            request_changes_disabled_reason: reason,
        };
    }

    if input.detail.is_none() {
        let reason = Some("Load pull request details before submitting.".to_owned());
        return ReviewSubmissionPolicy {
            can_approve: false,
            can_request_changes: false,
            approve_disabled_reason: reason.clone(),
            request_changes_disabled_reason: reason,
        };
    }

    if let Some(shared) = shared_submission_blocker(&input) {
        return ReviewSubmissionPolicy {
            can_approve: false,
            can_request_changes: false,
            approve_disabled_reason: Some(shared.clone()),
            request_changes_disabled_reason: Some(shared),
        };
    }

    let has_critical_or_high = input.findings.iter().any(|f| {
        matches!(f.severity, ReviewSeverity::Critical | ReviewSeverity::High)
            && !f.is_published()
    });
    let verdict_blocks_approve =
        matches!(input.verdict, Some(VerdictRecommendation::RequestChanges));

    let already_approved_without_rerequest = input
        .current_username
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .zip(input.detail)
        .is_some_and(|(username, detail)| {
            let re_requested = detail
                .review_requests
                .iter()
                .any(|r| r.kind == "user" && r.login.eq_ignore_ascii_case(username));
            !re_requested
                && get_latest_review_by_author(&detail.reviews, username)
                    .is_some_and(|r| r.state == "APPROVED")
        });

    let (can_approve, approve_disabled_reason) = if already_approved_without_rerequest {
        (
            false,
            Some("You already approved this pull request.".to_owned()),
        )
    } else if has_critical_or_high {
        (
            false,
            Some(
                "Unpublished critical/high findings are present. Discard false positives or address them before approving."
                    .to_owned(),
            ),
        )
    } else if verdict_blocks_approve && !input.findings.is_empty() {
        (
            false,
            Some(
                "AI verdict recommends requesting changes; discard unresolved findings or request changes."
                    .to_owned(),
            ),
        )
    } else {
        (true, None)
    };

    let has_body = !sanitize_review_text(input.body).is_empty();
    let (can_request_changes, request_changes_disabled_reason) =
        if input.unpublished_publishable_findings_count == 0 && !has_body {
            (
                false,
                Some(
                    "Requesting changes requires a top-level comment or at least one unpublished actionable finding."
                        .to_owned(),
                ),
            )
        } else {
            (true, None)
        };

    ReviewSubmissionPolicy {
        can_approve,
        can_request_changes,
        approve_disabled_reason,
        request_changes_disabled_reason,
    }
}

fn normalized_match_path(path: &str) -> String {
    path.trim()
        .trim_start_matches("./")
        .trim_start_matches('/')
        .to_ascii_lowercase()
}

fn match_paths_equivalent(a: &str, b: &str) -> bool {
    let ca = normalized_match_path(a);
    let cb = normalized_match_path(b);
    if ca.is_empty() || cb.is_empty() {
        return false;
    }
    if ca == cb {
        return true;
    }
    (ca.len() > cb.len() && ca.ends_with(&cb) && ca.as_bytes()[ca.len() - cb.len() - 1] == b'/')
        || (cb.len() > ca.len()
            && cb.ends_with(&ca)
            && cb.as_bytes()[cb.len() - ca.len() - 1] == b'/')
}

fn normalize_match_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

fn significant_tokens(s: &str) -> HashSet<String> {
    normalize_match_text(s)
        .split_whitespace()
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_string)
        .collect()
}

fn token_overlap(a: &HashSet<String>, b: &HashSet<String>) -> (usize, f32) {
    let denom = a.len().min(b.len());
    if denom == 0 {
        return (0, 0.0);
    }
    let common = a.intersection(b).count();
    (common, common as f32 / denom as f32)
}

fn lines_nearby(
    a_start: Option<u32>,
    a_end: Option<u32>,
    b_start: Option<u32>,
    b_end: Option<u32>,
    tolerance: u32,
) -> bool {
    let (Some(as_), Some(bs_)) = (a_start, b_start) else {
        return true;
    };
    let ae = a_end.unwrap_or(as_).max(as_);
    let be = b_end.unwrap_or(bs_).max(bs_);
    if as_ <= be && bs_ <= ae {
        return true;
    }
    let gap = if ae < bs_ { bs_ - ae } else { as_ - be };
    gap <= tolerance
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    trimmed.chars().take(max_chars).collect()
}

pub fn discarded_from_finding(finding: &ReviewFinding, discarded_at: String) -> DiscardedFinding {
    DiscardedFinding {
        file_path: finding.file_path.trim().to_string(),
        line_start: finding.line_start,
        line_end: finding.line_end,
        title: truncate_chars(&finding.title, 400),
        body: truncate_chars(&finding.body, 1_000),
        discarded_at,
    }
}

pub fn finding_matches_discarded(finding: &ReviewFinding, discarded: &DiscardedFinding) -> bool {
    if !match_paths_equivalent(&finding.file_path, &discarded.file_path) {
        return false;
    }

    let f_title = normalize_match_text(&finding.title);
    let d_title = normalize_match_text(&discarded.title);
    if !f_title.is_empty() && f_title == d_title {
        return true;
    }

    let f_title_tokens = significant_tokens(&finding.title);
    let d_title_tokens = significant_tokens(&discarded.title);
    let (title_common, title_ratio) = token_overlap(&f_title_tokens, &d_title_tokens);
    if title_common >= 2 && title_ratio >= 0.65 {
        return true;
    }

    if lines_nearby(
        finding.line_start,
        finding.line_end,
        discarded.line_start,
        discarded.line_end,
        15,
    ) {
        let f_combined = significant_tokens(&format!("{} {}", finding.title, finding.body));
        let d_combined = significant_tokens(&format!("{} {}", discarded.title, discarded.body));
        let (comb_common, comb_ratio) = token_overlap(&f_combined, &d_combined);
        if comb_common >= 3 && comb_ratio >= 0.45 {
            return true;
        }
    }

    false
}

fn discarded_entries_match(a: &DiscardedFinding, b: &DiscardedFinding) -> bool {
    if !match_paths_equivalent(&a.file_path, &b.file_path) {
        return false;
    }
    let at = normalize_match_text(&a.title);
    let bt = normalize_match_text(&b.title);
    if !at.is_empty() && at == bt {
        return true;
    }
    let (common, ratio) = token_overlap(&significant_tokens(&a.title), &significant_tokens(&b.title));
    common >= 2
        && ratio >= 0.75
        && lines_nearby(a.line_start, a.line_end, b.line_start, b.line_end, 10)
}

pub fn merge_discarded_findings(
    existing: &mut Vec<DiscardedFinding>,
    incoming: Vec<DiscardedFinding>,
) {
    const MAX_DISCARDED_PER_PR: usize = 100;
    for item in incoming {
        if item.file_path.trim().is_empty() || item.title.trim().is_empty() {
            continue;
        }
        if existing.iter().any(|e| discarded_entries_match(e, &item)) {
            continue;
        }
        existing.push(item);
    }
    if existing.len() > MAX_DISCARDED_PER_PR {
        let excess = existing.len() - MAX_DISCARDED_PER_PR;
        existing.drain(..excess);
    }
}

pub fn filter_discarded_findings(
    review: &mut GeneratedReview,
    discarded: &[DiscardedFinding],
) -> usize {
    if discarded.is_empty() {
        return 0;
    }
    let mut removed_locs: Vec<(String, Option<u32>, Option<u32>)> = Vec::new();
    let before = review.findings.len();
    review.findings.retain(|f| {
        if discarded.iter().any(|d| finding_matches_discarded(f, d)) {
            removed_locs.push((f.file_path.clone(), f.line_start, f.line_end));
            false
        } else {
            true
        }
    });
    let removed = before.saturating_sub(review.findings.len());
    if removed > 0 || !review.inline_comments.is_empty() {
        review.inline_comments.retain(|c| {
            let from_removed_finding = removed_locs.iter().any(|(path, ls, le)| {
                match_paths_equivalent(&c.path, path)
                    && lines_nearby(Some(c.line), Some(c.line), *ls, *le, 2)
            });
            if from_removed_finding {
                return false;
            }
            !discarded.iter().any(|d| {
                if !match_paths_equivalent(&c.path, &d.file_path)
                    || !lines_nearby(Some(c.line), Some(c.line), d.line_start, d.line_end, 15)
                {
                    return false;
                }
                let c_tokens = significant_tokens(&c.body);
                let d_tokens = significant_tokens(&format!("{} {}", d.title, d.body));
                let (common, ratio) = token_overlap(&c_tokens, &d_tokens);
                common >= 3 && ratio >= 0.45
            })
        });
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::GitHubThreadComment;

    fn sample_pr() -> GitHubPullRequestDetails {
        GitHubPullRequestDetails {
            repo: "org/repo".into(),
            pull_request_number: 1,
            author: "alice".into(),
            state: "OPEN".into(),
            head_sha: "abc1234".into(),
            ..Default::default()
        }
    }

    fn sample_finding(id: &str, path: &str, line: u32, body: &str) -> ReviewFinding {
        ReviewFinding {
            id: id.to_owned(),
            severity: ReviewSeverity::High,
            title: "Issue".to_owned(),
            file_path: path.to_owned(),
            line_start: Some(line),
            line_end: Some(line),
            code_snippet: None,
            body: body.to_owned(),
            suggested_comment_body: Some(body.to_owned()),
            fix_suggestion: None,
            confidence: 0.9,
            publication: None,
        }
    }

    #[test]
    fn normalizes_comment_dedup_key() {
        let k1 = get_review_comment_key("./src/main.rs", 42, "  Avoid   unwrapping\n here ");
        let k2 = get_review_comment_key("src/main.rs", 42, "avoid unwrapping here");
        assert_eq!(k1, k2);
    }

    #[test]
    fn reconciles_published_findings_from_threads() {
        let f1 = sample_finding("f1", "src/lib.rs", 10, "Check bounds before indexing.");
        let f2 = sample_finding("f2", "src/lib.rs", 25, "Missing error propagation.");
        let threads = vec![GitHubPullRequestReviewThread {
            id: "t1".to_owned(),
            path: Some("src/lib.rs".to_owned()),
            line: Some(10),
            is_resolved: false,
            is_outdated: false,
            comments: vec![GitHubThreadComment {
                author: "tiago".to_owned(),
                body: "Check bounds   before indexing.".to_owned(),
                created_at: Some("2026-11-10T12:00:00Z".to_owned()),
                url: Some("https://github.com/org/repo/pull/1#discussion_r1".to_owned()),
            }],
        }];

        let reconciled = reconcile_published_findings(&[f1, f2], &threads);
        assert!(reconciled[0].is_published());
        assert!(!reconciled[1].is_published());
    }

    #[test]
    fn enforces_review_submission_policy() {
        let pr = sample_pr();
        let f1 = sample_finding("f1", "src/lib.rs", 10, "Critical issue");
        let policy = get_review_submission_policy(ReviewSubmissionPolicyInput {
            submitting_review: false,
            current_username: Some("tiago"),
            detail: Some(&pr),
            reviewed_head_sha: Some("abc1234"),
            verdict: Some(VerdictRecommendation::RequestChanges),
            findings: &[f1],
            body: "",
            unpublished_publishable_findings_count: 1,
        });
        assert!(!policy.can_approve);
        assert!(policy.can_request_changes);

        let clean_policy = get_review_submission_policy(ReviewSubmissionPolicyInput {
            submitting_review: false,
            current_username: Some("tiago"),
            detail: Some(&pr),
            reviewed_head_sha: Some("abc1234"),
            verdict: Some(VerdictRecommendation::Approve),
            findings: &[],
            body: "",
            unpublished_publishable_findings_count: 0,
        });
        assert!(clean_policy.can_approve);
        assert!(!clean_policy.can_request_changes);

        let own_pr = get_review_submission_policy(ReviewSubmissionPolicyInput {
            submitting_review: false,
            current_username: Some("Alice"),
            detail: Some(&pr),
            reviewed_head_sha: Some("abc1234"),
            verdict: Some(VerdictRecommendation::Approve),
            findings: &[],
            body: "lgtm",
            unpublished_publishable_findings_count: 0,
        });
        assert!(!own_pr.can_approve);
        assert!(!own_pr.can_request_changes);

        let stale = get_review_submission_policy(ReviewSubmissionPolicyInput {
            submitting_review: false,
            current_username: Some("tiago"),
            detail: Some(&pr),
            reviewed_head_sha: Some("oldsha00"),
            verdict: Some(VerdictRecommendation::Approve),
            findings: &[],
            body: "lgtm",
            unpublished_publishable_findings_count: 0,
        });
        assert!(!stale.can_approve);
        assert!(!stale.can_request_changes);
    }

    #[test]
    fn filter_discarded_findings_suppresses_exact_and_shifted_rephrased_matches() {
        let mut f_exact = sample_finding(
            "f1",
            "src/service.rs",
            42,
            "Unwrapping the preview payload panics when the backend omits composition.",
        );
        f_exact.title = "Possible unwrap panic on missing composition".into();

        let mut f_shifted = sample_finding(
            "f2",
            "./src/service.rs",
            50,
            "Calling unwrap on the preview payload can panic if composition is missing.",
        );
        f_shifted.title = "Missing composition causes unwrap panic".into();

        let mut f_distinct = sample_finding(
            "f3",
            "src/service.rs",
            120,
            "Transaction is never committed when early returning.",
        );
        f_distinct.title = "Uncommitted database transaction".into();

        let mut f_other_file = sample_finding(
            "f4",
            "src/other.rs",
            42,
            "Unwrapping the preview payload panics when the backend omits composition.",
        );
        f_other_file.title = "Possible unwrap panic on missing composition".into();

        let mut review = GeneratedReview {
            summary: "Summary".into(),
            publishable_body: String::new(),
            verdict_recommendation: VerdictRecommendation::RequestChanges,
            severity: ReviewSeverity::High,
            findings: vec![f_exact, f_shifted, f_distinct, f_other_file],
            inline_comments: vec![],
            raw_output: String::new(),
            model_label: "Pi".into(),
            generated_at: "2026-12-01T16:00:00Z".into(),
            reviewed_head_sha: "abc1234".into(),
            diff_was_truncated: false,
            context_mode: None,
            source: None,
        };

        let discarded = vec![DiscardedFinding {
            file_path: "src/service.rs".into(),
            line_start: Some(42),
            line_end: Some(44),
            title: "Possible unwrap panic on missing composition".into(),
            body: "Unwrapping the preview payload panics when the backend omits composition.".into(),
            discarded_at: "2026-12-01T15:50:00Z".into(),
        }];

        let removed = filter_discarded_findings(&mut review, &discarded);
        assert_eq!(removed, 2);
        let remaining_ids: Vec<&str> = review.findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(remaining_ids, vec!["f3", "f4"]);
    }

    #[test]
    fn validates_code_suggestions_and_skips_prose_for_github() {
        assert!(is_valid_code_suggestion("let line = idx + 1;"));
        assert!(is_valid_code_suggestion(
            "if (event.key === 'Escape' && !isPending) onClose();"
        ));
        assert!(is_valid_code_suggestion("const url = `/api/${id}`;"));

        // Prose with inline markdown backticks (e.g. Portuguese/English explanations)
        assert!(!is_valid_code_suggestion(
            "Expor o `isPending` do `useRejectReceipt` para quem controla o modal: subir o hook para o `ModalRejectReceipt` ou passar um callback `onPendingChange`."
        ));
        // Plain prose sentence without code syntax
        assert!(!is_valid_code_suggestion(
            "Move the hook up to the parent component and guard close handlers."
        ));
        // Already fenced markdown
        assert!(!is_valid_code_suggestion("```ts\nconst x = 1;\n```"));
    }
}
