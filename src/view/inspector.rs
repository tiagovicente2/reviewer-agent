use rune::{col, icon, row, text, El, Tx};
use rune_kit::{
    Badge, BadgeVariant, FileNode, Kit, SegmentedControl, Tree, TreeItem,
};
use rune_theme_opencode::icons;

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

fn render_reviewers_tab(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let Some(pr) = &s.active_pr else {
        return col();
    };

    let decision_label = pr
        .review_decision
        .as_deref()
        .unwrap_or("PENDING");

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
                text("Review Decision")
                    .font(k.ty.small_medium)
                    .color(c.text_faint),
            )
            .child(
                row()
                    .gap(6.0)
                    .center_y()
                    .child(icon(&icons::SHIELD, 14.0).color(c.icon_base))
                    .child(
                        text(decision_label.to_string())
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    ),
            )
            .child(
                text(format!(
                    "{active_threads} active thread(s) · {resolved_threads} resolved"
                ))
                .font(k.ty.small)
                .color(c.text_muted),
            ),
    );

    // 2. Requested Reviewers
    let mut req_list = col().w_full().gap(6.0);
    if pr.review_requests.is_empty() {
        req_list = req_list.child(
            text("No pending review requests.")
                .font(k.ty.small)
                .color(c.text_faint),
        );
    } else {
        for req in &pr.review_requests {
            let prefix = if req.kind == "team" { "team/" } else { "@" };
            req_list = req_list.child(
                row()
                    .w_full()
                    .center_y()
                    .justify_between()
                    .padding(8.0)
                    .radius(k.radius.sm)
                    .fill(c.layer_01)
                    .border(0.5, c.border_weak)
                    .child(
                        text(format!("{prefix}{}", req.login))
                            .font(k.ty.ui)
                            .color(c.text_base),
                    )
                    .child(
                        Badge::new(req.kind.clone())
                            .variant(BadgeVariant::Subtle)
                            .build(k),
                    ),
            );
        }
    }

    content = content.child(
        col()
            .w_full()
            .gap(6.0)
            .child(
                text("Requested Reviewers")
                    .font(k.ty.ui_medium)
                    .color(c.text_base),
            )
            .child(req_list),
    );

    // 3. Submitted Reviews
    let mut rev_list = col().w_full().gap(6.0);
    if pr.reviews.is_empty() {
        rev_list = rev_list.child(
            text("No reviews submitted yet.")
                .font(k.ty.small)
                .color(c.text_faint),
        );
    } else {
        for rev in &pr.reviews {
            rev_list = rev_list.child(
                row()
                    .w_full()
                    .center_y()
                    .justify_between()
                    .padding(8.0)
                    .radius(k.radius.sm)
                    .fill(c.layer_01)
                    .border(0.5, c.border_weak)
                    .child(
                        text(format!("@{}", rev.author))
                            .font(k.ty.ui)
                            .color(c.text_base),
                    )
                    .child(
                        Badge::new(rev.state.clone())
                            .variant(BadgeVariant::Neutral)
                            .build(k),
                    ),
            );
        }
    }

    content = content.child(
        col()
            .w_full()
            .gap(6.0)
            .child(
                text("Submitted Reviews")
                    .font(k.ty.ui_medium)
                    .color(c.text_base),
            )
            .child(rev_list),
    );

    scroll_y(content)
        .key("inspector-reviewers-scroll")
        .w_full()
        .h_full()
        .min_h(0.0)
}
