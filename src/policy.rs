//! Review publication deduplication, thread reconciliation, and submission policy enforcement.

use std::collections::{HashMap, HashSet};

use crate::model::{
    GitHubPullRequestDetails, GitHubPullRequestReview, GitHubPullRequestReviewThread,
    ReviewFinding, ReviewFindingPublication, ReviewSeverity, VerdictRecommendation,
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

/// Formats the GitHub inline comment body for a finding, appending a GitHub `suggestion` block if
/// `fix_suggestion` is present.
pub fn format_finding_comment_body(finding: &ReviewFinding) -> String {
    let base = sanitize_review_text(finding.comment_body());
    if base.is_empty() {
        return String::new();
    }
    if let Some(fix) = finding
        .fix_suggestion
        .as_deref()
        .map(str::trim_end)
        .filter(|s| !s.trim().is_empty())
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

/// Returns whether a finding meets the threshold to be published as an inline GitHub PR comment.
pub fn is_publishable_finding(finding: &ReviewFinding) -> bool {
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
    if finding.comment_body().trim().is_empty() {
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
    if let Some(latest) = get_latest_review_by_author(&detail.reviews, username)
        && matches!(latest.state.as_str(), "APPROVED" | "CHANGES_REQUESTED")
    {
        return Some("You already submitted a final review for this pull request.".to_owned());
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

    let (can_approve, approve_disabled_reason) = if has_critical_or_high {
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
}
