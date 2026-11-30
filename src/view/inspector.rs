use std::collections::{HashMap, HashSet};

use rune::{col, icon, row, text, Color, El, TextStyle, Tx};
use rune_kit::{
    Badge, BadgeVariant, FileNode, Kit, SegmentedControl, Tree, TreeItem,
};
use rune_theme_opencode::icons;

use crate::model::GitHubPullRequestDetails;
use crate::state::{find_file_index, AppState, FileMeta, InspectorTab, WorkspaceTab};
use crate::view::{mono_small, scroll_y, severity_pill, skeleton_bar};

fn file_node_label(n: &FileNode<FileMeta>) -> &str {
    &n.name
}

pub fn view(s: &AppState, k: &Kit) -> El {
    let c = &k.c;

    let findings_len = s
        .active_review
        .as_ref()
        .map(|r| r.findings.len())
        .unwrap_or(0);
    let files_len = s.diff.files().len().max(
        s.active_pr
            .as_ref()
            .map(|p| p.changed_files_count)
            .unwrap_or(0),
    );

    let tab_labels = [
        format!("Files {files_len}"),
        format!("Issues {findings_len}"),
        "People".to_string(),
    ];
    let selected_tab = match s.inspector_tab {
        InspectorTab::Files => Some(0),
        InspectorTab::Findings => Some(1),
        InspectorTab::Reviewers => Some(2),
    };

    let tab_bar = SegmentedControl::new(&tab_labels, selected_tab)
        .label("Inspector section")
        .width(None)
        .on_pick(|s: &mut AppState, idx, _| {
            s.inspector_tab = match idx {
                1 => InspectorTab::Findings,
                2 => InspectorTab::Reviewers,
                _ => InspectorTab::Files,
            };
        })
        .build(k)
        .key("inspector-tabs");

    let header = col()
        .key("inspector-header")
        .w_full()
        .padding(10.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], c.border_weak)
        .child(tab_bar);

    let body = match s.inspector_tab {
        InspectorTab::Files => render_files_tab(s, k),
        InspectorTab::Findings => render_findings_tab(s, k),
        InspectorTab::Reviewers => render_reviewers_tab(s, k),
    };

    col()
        .key("inspector-root")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(c.bg_base)
        .child(header)
        .child(body.grow(1.0).min_h(0.0))
}

fn render_files_tab(s: &AppState, k: &Kit) -> El {
    let c = k.c;

    let has_pr_files = s.active_pr.as_ref().is_some_and(|p| !p.files.is_empty());
    if s.diff.files().is_empty() && !has_pr_files {
        if s.pr_loading || s.diff_loading {
            return col()
                .key("inspector-files-loading")
                .w_full()
                .h_full()
                .padding(14.0)
                .gap(8.0)
                .child(
                    text("Loading changed files...")
                        .font(k.ty.small)
                        .color(k.c.text_muted),
                )
                .child(skeleton_bar(k, None, 20.0))
                .child(skeleton_bar(k, Some(190.0), 20.0))
                .child(skeleton_bar(k, Some(220.0), 20.0))
                .child(skeleton_bar(k, Some(170.0), 20.0));
        }
        return col()
            .w_full()
            .h_full()
            .padding(16.0)
            .child(
                text("No changed files loaded.")
                    .font(k.ty.small)
                    .color(k.c.text_muted),
            );
    }

    let tree = Tree::new(
        |s: &AppState| &s.file_tree,
        |s: &mut AppState| &mut s.file_tree,
        file_node_label,
    )
    .name("Changed files")
    .row(move |n, r| {
        let mut item = TreeItem::file(n, r);
        if let Some(meta) = &n.data {
            item = item.changes(meta.additions, meta.deletions);
            if meta.findings_count > 0 {
                item = item
                    .dot(c.warning.fg)
                    .badge(format!("{}", meta.findings_count));
            }
        }
        item
    })
    .on_select(|s: &mut AppState, id: &str, tx: &mut Tx| {
        if let Some(file_idx) = find_file_index(s.diff.files(), id) {
            s.active_tab = WorkspaceTab::Changes;
            s.diff.scroll_to_file(file_idx, tx);
        } else if s.diff_loading {
            s.active_tab = WorkspaceTab::Changes;
        }
    })
    .build(s, k)
    .grow(1.0)
    .min_h(0.0);

    col()
        .key("inspector-files-body")
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(8.0)
        .child(tree)
}

fn render_findings_tab(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let Some(review) = &s.active_review else {
        return col()
            .w_full()
            .h_full()
            .padding(16.0)
            .gap(8.0)
            .child(
                text("No AI review findings yet.")
                    .font(k.ty.ui_medium)
                    .color(c.text_base),
            )
            .child(
                text("Click 'Run AI Review' in the toolbar to analyze this pull request.")
                    .font(k.ty.small)
                    .color(c.text_muted)
                    .wrap(),
            );
    };

    if review.findings.is_empty() {
        return col()
            .w_full()
            .h_full()
            .padding(16.0)
            .child(
                text("Zero findings reported by the AI reviewer.")
                    .font(k.ty.small)
                    .color(c.text_muted),
            );
    }

    let mut list = col().w_full().padding(10.0).gap(6.0);
    for finding in &review.findings {
        let f_id = finding.id.clone();
        let loc = finding.location_label();
        let item = col()
            .key(format!("insp-finding-{}", finding.id))
            .role("button")
            .label(finding.title.clone())
            .w_full()
            .padding(10.0)
            .gap(6.0)
            .radius(k.radius.sm)
            .fill(c.layer_01)
            .border(1.0, c.border_weak)
            .hover(c.hover)
            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                s.jump_to_finding_in_diff(&f_id, tx);
            })
            .child(
                row()
                    .w_full()
                    .center_y()
                    .justify_between()
                    .gap(6.0)
                    .child(severity_pill(k, finding.severity))
                    .children(if finding.is_published() {
                        Some(
                            Badge::new("Published")
                                .variant(BadgeVariant::Accent)
                                .build(k),
                        )
                    } else {
                        None
                    }),
            )
            .child(
                text(finding.title.clone())
                    .font(k.ty.ui_medium)
                    .color(c.text_base)
                    .wrap(),
            )
            .child(
                text(loc)
                    .font(mono_small(k))
                    .color(c.text_muted)
                    .truncate(),
            );
        list = list.child(item);
    }

    scroll_y(list)
        .key("inspector-findings-scroll")
        .w_full()
        .h_full()
        .min_h(0.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ReviewerStatus {
    ChangesRequested,
    Approved,
    Pending,
    Dismissed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReviewerEntry {
    label: String,
    is_team: bool,
    status: ReviewerStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PeopleSummary {
    reviewers: Vec<ReviewerEntry>,
    commenters: Vec<String>,
}

/// Deduplicates GitHub's raw `reviews` + `review_requests` into one row per unique reviewer
/// (matching GitHub's PR Reviewers sidebar) and separates non-author comment-only participants.
fn summarize_people(pr: &GitHubPullRequestDetails) -> PeopleSummary {
    let pr_author_lower = pr.author.trim().to_ascii_lowercase();

    // Sort reviews chronologically (RFC3339 timestamps sort lexicographically), preserving input
    // order as a tie-breaker when timestamps are missing or equal.
    let mut ordered_reviews: Vec<(usize, &crate::model::GitHubPullRequestReview)> =
        pr.reviews.iter().enumerate().collect();
    ordered_reviews.sort_by(|(idx_a, a), (idx_b, b)| {
        (
            a.submitted_at.is_none(),
            a.submitted_at.as_deref().unwrap_or(""),
            *idx_a,
        )
            .cmp(&(
                b.submitted_at.is_none(),
                b.submitted_at.as_deref().unwrap_or(""),
                *idx_b,
            ))
    });

    // Reduce each non-author participant's review history to their effective status.
    // On GitHub, inline thread replies create `COMMENTED` review objects; those never overwrite an
    // existing formal verdict (`APPROVED`, `CHANGES_REQUESTED`, or `DISMISSED`).
    struct ReviewHistory {
        display_login: String,
        formal_status: Option<ReviewerStatus>,
        commented: bool,
    }
    let mut by_user: HashMap<String, ReviewHistory> = HashMap::new();
    for (_, rev) in ordered_reviews {
        let login = rev.author.trim();
        if login.is_empty() {
            continue;
        }
        let lower = login.to_ascii_lowercase();
        if !pr_author_lower.is_empty() && lower == pr_author_lower {
            continue;
        }
        let state = rev.state.trim().to_ascii_uppercase();
        if state.is_empty() || state == "PENDING" {
            continue;
        }

        let entry = by_user.entry(lower).or_insert_with(|| ReviewHistory {
            display_login: login.to_string(),
            formal_status: None,
            commented: false,
        });
        entry.display_login = login.to_string();
        match state.as_str() {
            "APPROVED" => entry.formal_status = Some(ReviewerStatus::Approved),
            "CHANGES_REQUESTED" => entry.formal_status = Some(ReviewerStatus::ChangesRequested),
            "DISMISSED" => entry.formal_status = Some(ReviewerStatus::Dismissed),
            "COMMENTED" => entry.commented = true,
            _ => {}
        }
    }

    let mut reviewers: Vec<ReviewerEntry> = Vec::new();
    let mut requested_users: HashSet<String> = HashSet::new();
    let mut seen_teams: HashSet<String> = HashSet::new();

    for req in &pr.review_requests {
        let login = req.login.trim();
        if login.is_empty() {
            continue;
        }
        let lower = login.to_ascii_lowercase();
        if req.kind.eq_ignore_ascii_case("team") {
            if seen_teams.insert(lower) {
                reviewers.push(ReviewerEntry {
                    label: format!("team/{login}"),
                    is_team: true,
                    status: ReviewerStatus::Pending,
                });
            }
        } else {
            if !pr_author_lower.is_empty() && lower == pr_author_lower {
                continue;
            }
            if requested_users.insert(lower) {
                reviewers.push(ReviewerEntry {
                    label: format!("@{login}"),
                    is_team: false,
                    status: ReviewerStatus::Pending,
                });
            }
        }
    }

    let mut commenters: Vec<String> = Vec::new();
    for (lower, hist) in by_user {
        if requested_users.contains(&lower) {
            continue;
        }
        if let Some(status) = hist.formal_status {
            reviewers.push(ReviewerEntry {
                label: format!("@{}", hist.display_login),
                is_team: false,
                status,
            });
        } else if hist.commented {
            commenters.push(format!("@{}", hist.display_login));
        }
    }

    reviewers.sort_by(|a, b| {
        (a.status, a.is_team, a.label.to_ascii_lowercase())
            .cmp(&(b.status, b.is_team, b.label.to_ascii_lowercase()))
    });
    commenters.sort_by_key(|a| a.to_ascii_lowercase());

    PeopleSummary {
        reviewers,
        commenters,
    }
}

fn format_review_decision(raw: Option<&str>) -> String {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if s.eq_ignore_ascii_case("APPROVED") => "Approved".into(),
        Some(s) if s.eq_ignore_ascii_case("CHANGES_REQUESTED") => "Changes requested".into(),
        Some(s) if s.eq_ignore_ascii_case("REVIEW_REQUIRED") => "Review required".into(),
        Some(s) if s.eq_ignore_ascii_case("PENDING") => "Pending review".into(),
        Some(other) => {
            let spaced = other.replace('_', " ").to_ascii_lowercase();
            let mut chars = spaced.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => "Pending review".into(),
            }
        }
        None => "Pending review".into(),
    }
}

fn format_thread_summary(active: usize, resolved: usize) -> String {
    match (active, resolved) {
        (0, 0) => "No review threads".into(),
        (a, 0) => {
            let noun = if a == 1 { "thread" } else { "threads" };
            format!("{a} unresolved {noun}")
        }
        (0, r) => {
            let noun = if r == 1 { "thread" } else { "threads" };
            format!("{r} resolved {noun}")
        }
        (a, r) => format!("{a} unresolved · {r} resolved"),
    }
}

fn reviewer_status_pill(k: &Kit, status: ReviewerStatus) -> El {
    let c = &k.c;
    match status {
        ReviewerStatus::Approved => {
            toned_pill(k, "Approved", c.success.bg, c.success.fg, c.success.border)
        }
        ReviewerStatus::ChangesRequested => toned_pill(
            k,
            "Changes requested",
            c.danger.bg,
            c.danger.fg,
            c.danger.border,
        ),
        ReviewerStatus::Pending => Badge::new("Pending").variant(BadgeVariant::Subtle).build(k),
        ReviewerStatus::Dismissed => Badge::new("Dismissed").variant(BadgeVariant::Subtle).build(k),
    }
}

fn toned_pill(k: &Kit, label: &str, bg: Color, fg: Color, border: Color) -> El {
    row()
        .h(20.0)
        .px(7.0)
        .center()
        .radius(4.0)
        .fill(bg)
        .border(0.5, border)
        .child(
            text(label)
                .font(TextStyle {
                    line_height: 12.0,
                    ..k.ty.small_medium
                })
                .color(fg),
        )
}

fn person_row(k: &Kit, label: String, badge: El) -> El {
    let c = &k.c;
    row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(8.0)
        .padding(8.0)
        .radius(k.radius.sm)
        .fill(c.layer_01)
        .border(0.5, c.border_weak)
        .child(
            text(label)
                .font(k.ty.ui)
                .color(c.text_base)
                .truncate()
                .shrink(),
        )
        .child(badge)
}

fn render_reviewers_tab(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let Some(pr) = &s.active_pr else {
        return col();
    };

    let decision_raw = pr.review_decision.as_deref();
    let decision_label = format_review_decision(decision_raw);
    let (decision_icon, decision_color) = match decision_raw.map(str::trim) {
        Some(d) if d.eq_ignore_ascii_case("APPROVED") => (&icons::CIRCLE_CHECK, c.success.fg),
        Some(d) if d.eq_ignore_ascii_case("CHANGES_REQUESTED") => {
            (&icons::CIRCLE_BAN_SIGN, c.danger.fg)
        }
        Some(d) if d.eq_ignore_ascii_case("REVIEW_REQUIRED") => (&icons::SHIELD, c.warning.fg),
        _ => (&icons::SHIELD, c.icon_muted),
    };

    let active_threads = pr
        .review_threads
        .iter()
        .filter(|t| !t.is_resolved)
        .count();
    let resolved_threads = pr
        .review_threads
        .iter()
        .filter(|t| t.is_resolved)
        .count();

    let summary = summarize_people(pr);
    let mut content = col().w_full().padding(12.0).gap(14.0);

    // 1. Review Status Summary
    content = content.child(
        col()
            .w_full()
            .padding(10.0)
            .gap(6.0)
            .radius(k.radius.sm)
            .fill(c.layer_01)
            .border(1.0, c.border_weak)
            .child(
                text("Review Status")
                    .font(k.ty.small_medium)
                    .color(c.text_faint),
            )
            .child(
                row()
                    .gap(6.0)
                    .center_y()
                    .child(icon(decision_icon, 14.0).color(decision_color))
                    .child(
                        text(decision_label)
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    ),
            )
            .child(
                text(format_thread_summary(active_threads, resolved_threads))
                    .font(k.ty.small)
                    .color(c.text_muted),
            ),
    );

    // 2. Author
    if !pr.author.trim().is_empty() {
        content = content.child(
            col()
                .w_full()
                .gap(6.0)
                .child(text("Author").font(k.ty.ui_medium).color(c.text_base))
                .child(person_row(
                    k,
                    format!("@{}", pr.author.trim()),
                    Badge::new("Author").variant(BadgeVariant::Subtle).build(k),
                )),
        );
    }

    // 3. Reviewers (deduplicated: one row per reviewer or team)
    let mut rev_list = col().w_full().gap(6.0);
    if summary.reviewers.is_empty() {
        rev_list = rev_list.child(
            text("No reviewers assigned yet.")
                .font(k.ty.small)
                .color(c.text_faint),
        );
    } else {
        for entry in &summary.reviewers {
            rev_list = rev_list.child(person_row(
                k,
                entry.label.clone(),
                reviewer_status_pill(k, entry.status),
            ));
        }
    }

    content = content.child(
        col()
            .w_full()
            .gap(6.0)
            .child(text("Reviewers").font(k.ty.ui_medium).color(c.text_base))
            .child(rev_list),
    );

    // 4. Non-author comment-only participants (only shown when present, deduplicated)
    if !summary.commenters.is_empty() {
        let mut comment_list = col().w_full().gap(6.0);
        for login in &summary.commenters {
            comment_list = comment_list.child(person_row(
                k,
                login.clone(),
                Badge::new("Commented")
                    .variant(BadgeVariant::Subtle)
                    .build(k),
            ));
        }
        content = content.child(
            col()
                .w_full()
                .gap(6.0)
                .child(text("Commented").font(k.ty.ui_medium).color(c.text_base))
                .child(comment_list),
        );
    }

    scroll_y(content)
        .key("inspector-reviewers-scroll")
        .w_full()
        .h_full()
        .min_h(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{GitHubPullRequestReview, GitHubPullRequestReviewRequest};

    fn rev(author: &str, state: &str, ts: &str) -> GitHubPullRequestReview {
        GitHubPullRequestReview {
            author: author.into(),
            state: state.into(),
            submitted_at: Some(ts.into()),
        }
    }

    fn req(login: &str, kind: &str) -> GitHubPullRequestReviewRequest {
        GitHubPullRequestReviewRequest {
            login: login.into(),
            kind: kind.into(),
        }
    }

    #[test]
    fn deduplicates_reviews_and_excludes_author_comments() {
        let pr = GitHubPullRequestDetails {
            author: "jeancatarinapx".into(),
            review_requests: vec![
                req("squad-contracts", "team"),
                req("tiagovicente2", "user"),
            ],
            reviews: vec![
                rev("tiagovicente2", "DISMISSED", "2026-11-27T10:00:00Z"),
                rev("leonardogbxv", "DISMISSED", "2026-11-27T10:05:00Z"),
                rev("jeancatarinapx", "COMMENTED", "2026-11-27T10:10:00Z"),
                rev("jeancatarinapx", "COMMENTED", "2026-11-27T10:15:00Z"),
                rev("leonardogbxv", "APPROVED", "2026-11-27T10:20:00Z"),
            ],
            ..Default::default()
        };

        let summary = summarize_people(&pr);
        assert_eq!(
            summary.reviewers,
            vec![
                ReviewerEntry {
                    label: "@leonardogbxv".into(),
                    is_team: false,
                    status: ReviewerStatus::Approved,
                },
                ReviewerEntry {
                    label: "@tiagovicente2".into(),
                    is_team: false,
                    status: ReviewerStatus::Pending,
                },
                ReviewerEntry {
                    label: "team/squad-contracts".into(),
                    is_team: true,
                    status: ReviewerStatus::Pending,
                },
            ]
        );
        assert!(summary.commenters.is_empty());
    }

    #[test]
    fn preserves_verdict_across_subsequent_comments_and_dedupes_commenters() {
        let pr = GitHubPullRequestDetails {
            author: "author-one".into(),
            review_requests: vec![req("re-requested", "user")],
            reviews: vec![
                rev("alice", "APPROVED", "2026-11-27T10:00:00Z"),
                rev("alice", "COMMENTED", "2026-11-27T10:30:00Z"),
                rev("bob", "CHANGES_REQUESTED", "2026-11-27T10:05:00Z"),
                rev("bob", "COMMENTED", "2026-11-27T10:25:00Z"),
                rev("carol", "COMMENTED", "2026-11-27T10:10:00Z"),
                rev("Carol", "COMMENTED", "2026-11-27T10:40:00Z"),
                rev("dave", "DISMISSED", "2026-11-27T10:12:00Z"),
                rev("re-requested", "APPROVED", "2026-11-27T09:00:00Z"),
            ],
            ..Default::default()
        };

        let summary = summarize_people(&pr);
        assert_eq!(
            summary.reviewers,
            vec![
                ReviewerEntry {
                    label: "@bob".into(),
                    is_team: false,
                    status: ReviewerStatus::ChangesRequested,
                },
                ReviewerEntry {
                    label: "@alice".into(),
                    is_team: false,
                    status: ReviewerStatus::Approved,
                },
                ReviewerEntry {
                    label: "@re-requested".into(),
                    is_team: false,
                    status: ReviewerStatus::Pending,
                },
                ReviewerEntry {
                    label: "@dave".into(),
                    is_team: false,
                    status: ReviewerStatus::Dismissed,
                },
            ]
        );
        assert_eq!(summary.commenters, vec!["@Carol".to_string()]);
    }

    #[test]
    fn formats_decision_and_thread_counts_cleanly() {
        assert_eq!(
            format_review_decision(Some("REVIEW_REQUIRED")),
            "Review required"
        );
        assert_eq!(format_review_decision(Some("APPROVED")), "Approved");
        assert_eq!(
            format_review_decision(Some("CHANGES_REQUESTED")),
            "Changes requested"
        );
        assert_eq!(format_review_decision(None), "Pending review");

        assert_eq!(format_thread_summary(0, 0), "No review threads");
        assert_eq!(format_thread_summary(0, 2), "2 resolved threads");
        assert_eq!(format_thread_summary(1, 0), "1 unresolved thread");
        assert_eq!(format_thread_summary(1, 2), "1 unresolved · 2 resolved");
    }
}
