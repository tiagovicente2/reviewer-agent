use rune::{col, el, icon, row, text, Color, Cursor, El, Spring, TextEdit, Tx};
use rune_kit::diff::{Annotation, DiffMode, DiffView, FoldRow, LineRange};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    Markdown, SegmentedControl, TextArea,
};
use rune_theme_opencode::icons;

use crate::model::{GitHubPullRequestReviewThread, ReviewFinding, Tone};
use crate::policy::can_manually_publish_finding;
use crate::state::{AppState, InlineComposerTarget, WorkspaceTab};
use crate::view::{mono_small, severity_colors, severity_pill, skeleton_bar};

pub fn loading_view(k: &Kit) -> El {
    let c = &k.c;
    col()
        .key("changes-loading-card")
        .w_full()
        .h_full()
        .padding(20.0)
        .gap(12.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(icon(&icons::REFRESH, 14.0).color(c.info.fg))
                .child(
                    text("Loading unified diff from GitHub...")
                        .font(k.ty.body_medium)
                        .color(c.text_base),
                ),
        )
        .child(
            col()
                .w_full()
                .padding(14.0)
                .gap(10.0)
                .radius(k.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_weak)
                .child(skeleton_bar(k, Some(280.0), 14.0))
                .child(skeleton_bar(k, None, 11.0))
                .child(skeleton_bar(k, Some(640.0), 11.0))
                .child(skeleton_bar(k, Some(520.0), 11.0))
                .child(skeleton_bar(k, Some(590.0), 11.0)),
        )
}

pub fn view(s: &AppState, k: &Kit) -> El {
    let c = &k.c;

    // 1. Diff Control Bar
    let mode_idx = match s.diff.mode() {
        DiffMode::Unified => Some(0),
        DiffMode::Split => Some(1),
    };
    let mode_toggle = SegmentedControl::new(&["Unified", "Split"], mode_idx)
        .label("Diff layout mode")
        .fit()
        .on_pick(|s: &mut AppState, idx, tx: &mut Tx| {
            let mode = if idx == 1 {
                DiffMode::Split
            } else {
                DiffMode::Unified
            };
            s.diff.set_mode(mode);
            tx.motion(Spring::new(0.25, 0.0));
        })
        .build(k)
        .key("diff-mode-segmented");

    let wrap_on = s.diff.wrap();
    let wrap_btn = Button::new(if wrap_on { "Wrap: On" } else { "Wrap: Off" })
        .variant(if wrap_on {
            ButtonVariant::Neutral
        } else {
            ButtonVariant::Ghost
        })
        .control_size(ControlSize::Small)
        .on_press(|s: &mut AppState| {
            let next = !s.diff.wrap();
            s.diff.set_wrap(next);
        })
        .build(k)
        .key("diff-wrap-toggle");

    let expand_all_btn = Button::new("Expand All")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut AppState| {
            for i in 0..s.diff.files().len() {
                s.diff.set_collapsed(i, false);
            }
        })
        .build(k)
        .key("diff-expand-all");

    let collapse_all_btn = Button::new("Collapse All")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut AppState| {
            for i in 0..s.diff.files().len() {
                s.diff.set_collapsed(i, true);
            }
        })
        .build(k)
        .key("diff-collapse-all");

    let bar = row()
        .key("diff-toolbar")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .fill(c.bg_base)
        .border_sides([0.0, 0.0, 1.0, 0.0], c.border_weak)
        .center_y()
        .justify_between()
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(mode_toggle)
                .child(wrap_btn)
                .child(expand_all_btn)
                .child(collapse_all_btn),
        )
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    text("Hover line number & click + to comment · j/k hunks · ]/[ files")
                        .font(k.ty.small)
                        .color(c.text_faint),
                ),
        );

    if s.diff.files().is_empty() {
        if s.diff_loading {
            return col()
                .key("diff-loading")
                .w_full()
                .h_full()
                .min_h(0.0)
                .child(bar)
                .child(loading_view(k).grow(1.0).min_h(0.0));
        }
        let msg = if let Some(pr) = &s.active_pr {
            if let Some(err) = &pr.diff_error {
                err.clone()
            } else if pr.changed_files_count > 300 {
                format!(
                    "GitHub cannot generate a unified diff for this pull request because it exceeds 300 changed files ({} files changed, +{} / −{}). View the full files breakdown in the Overview tab.",
                    pr.changed_files_count, pr.additions, pr.deletions
                )
            } else if pr.changed_files_count > 0 {
                format!(
                    "Diff is not available for this pull request ({} files changed).",
                    pr.changed_files_count
                )
            } else {
                "No diff hunks available for this pull request.".to_string()
            }
        } else {
            "No diff hunks available for this pull request.".to_string()
        };

        let mut empty_actions = row().gap(8.0).center_y();
        if let Some(pr) = &s.active_pr {
            let repo = pr.repo.clone();
            let num = pr.pull_request_number;
            empty_actions = empty_actions
                .child(
                    Button::new("Retry Diff")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .icon(&icons::REFRESH)
                        .on_press(move |s: &mut AppState| {
                            s.select_pull_request(&repo, num, true);
                        })
                        .build(k)
                        .key("retry-diff-empty"),
                )
                .child(
                    Button::new("View Changed Files in Overview")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| {
                            s.active_tab = WorkspaceTab::Overview;
                        })
                        .build(k)
                        .key("diff-empty-goto-overview"),
                );
        }

        return col()
            .key("diff-empty")
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(bar)
            .child(
                col()
                    .grow(1.0)
                    .w_full()
                    .center()
                    .padding(32.0)
                    .gap(12.0)
                    .child(
                        text(msg)
                            .font(k.ty.body_medium)
                            .color(c.text_muted)
                            .wrap(),
                    )
                    .child(empty_actions),
            );
    }

    let kit_for_ann = k.clone();
    let kit_for_hdr = k.clone();

    let diff_el = DiffView::new(|s: &AppState| &s.diff, |s: &mut AppState| &mut s.diff)
        .key("pr-diff-view")
        .fold_row(FoldRow::LineInfo)
        .header_actions(move |s: &AppState, file_idx: usize| {
            render_file_header_actions(&kit_for_hdr, s, file_idx)
        })
        .on_comment(|s: &mut AppState, range: LineRange, _: &mut Tx| {
            s.diff.set_selection(Some(range));
            s.inline_composer = Some(InlineComposerTarget::NewComment {
                file_idx: range.file,
                range,
            });
            s.inline_comment_edit = TextEdit::new("");
            s.rebuild_diff_annotations();
        })
        .on_visible_file(|s: &mut AppState, file_idx: usize| {
            if let Some(f) = s.diff.files().get(file_idx) {
                let path = f.path();
                if s.active_visible_diff_path.as_deref() != Some(path) {
                    let owned = path.to_string();
                    s.file_tree.select(&owned);
                    s.active_visible_diff_path = Some(owned);
                }
            }
        })
        .annotation(move |s: &AppState, a: &Annotation| {
            render_annotation(&kit_for_ann, s, a)
        })
        .build(s, k);

    let mut root = col()
        .key("changes-tab-root")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(c.bg_base)
        .child(bar);

    if let Some(pr) = &s.active_pr
        && let Some(err) = &pr.diff_error
    {
        let repo = pr.repo.clone();
        let num = pr.pull_request_number;
        root = root.child(
            row()
                .key("changes-diff-warning-banner")
                .w_full()
                .px(14.0)
                .py(8.0)
                .gap(10.0)
                .center_y()
                .justify_between()
                .fill(c.warning.bg)
                .border_sides([0.0, 0.0, 1.0, 0.0], c.warning.border)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(icon(&icons::WARNING, 14.0).color(c.warning.fg))
                        .child(text(err.clone()).font(k.ty.small).color(c.text_base).wrap()),
                )
                .child(
                    Button::new("Retry Diff")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .icon(&icons::REFRESH)
                        .on_press(move |s: &mut AppState| s.select_pull_request(&repo, num, true))
                        .build(k)
                        .key("retry-diff-banner"),
                ),
        );
    }

    root.child(diff_el.grow(1.0).min_h(0.0).clip_rounded(0.0))
}

fn render_file_header_actions(k: &Kit, s: &AppState, file_idx: usize) -> El {
    let Some(file) = s.diff.files().get(file_idx) else {
        return row();
    };
    let path = file.path().to_string();
    let finding_count = s.diff_file_finding_counts.get(file_idx).copied().unwrap_or(0);

    let row_hover = Color {
        a: 0.04,
        ..k.c.text_base
    };
    let mut actions = row().h(42.0).gap(6.0).center_y().child(
        el()
            .key(format!("diff-header-row-toggle-{file_idx}"))
            .pin(Some(-4000.0), Some(0.0), Some(-10.0), Some(0.0))
            .cursor(Cursor::Pointer)
            .hover(row_hover)
            .on_press(move |s: &mut AppState| {
                let cur = s.diff.collapsed(file_idx);
                s.diff.set_collapsed(file_idx, !cur);
            }),
    );
    if finding_count > 0 {
        actions = actions.child(
            Badge::new(format!("{finding_count} AI finding(s)"))
                .variant(BadgeVariant::Accent)
                .build(k),
        );
    }

    let copy_path = path.clone();
    actions.child(
        IconButton::new(&icons::COPY)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .help("Copy file path")
            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                tx.copy(copy_path.clone());
                s.push_toast(
                    Tone::Info,
                    "Copied file path",
                    Some(copy_path.clone()),
                    tx,
                );
            })
            .build(k)
            .key(format!("copy-path-{file_idx}")),
    )
}

fn render_annotation(k: &Kit, s: &AppState, a: &Annotation) -> El {
    if let Some(t_idx_str) = a.id.strip_prefix("thread:")
        && let Ok(t_idx) = t_idx_str.parse::<usize>()
        && let Some(thread) = s
            .active_pr
            .as_ref()
            .and_then(|pr| pr.review_threads.get(t_idx))
    {
        return render_thread_card(k, thread, a);
    }

    if let Some(finding_id) = a.id.strip_prefix("finding:")
        && let Some(review) = &s.active_review
        && let Some(finding) = s
            .finding_idx_by_id
            .get(finding_id)
            .and_then(|&idx| review.findings.get(idx))
    {
        return render_finding_card(k, s, finding);
    }

    if a.id == "composer" {
        return render_composer_card(k, s, a);
    }

    col()
}

fn render_thread_card(k: &Kit, thread: &GitHubPullRequestReviewThread, a: &Annotation) -> El {
    let c = &k.c;
    let status_label = if thread.is_resolved {
        "Resolved thread"
    } else if thread.is_outdated {
        "Outdated thread"
    } else {
        "GitHub Review Thread"
    };

    let mut comments_col = col().w_full().gap(8.0);
    for (idx, comment) in thread.comments.iter().enumerate() {
        let mut hdr = row()
            .w_full()
            .center_y()
            .justify_between()
            .child(
                row()
                    .gap(6.0)
                    .center_y()
                    .child(icon(&icons::COMMENT, 13.0).color(c.icon_muted))
                    .child(
                        text(format!("@{}", comment.author))
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    )
                    .child(
                        text(format!("on line {}", a.at.line))
                            .font(k.ty.small)
                            .color(c.text_faint),
                    ),
            );

        if idx == 0 {
            hdr = hdr.child(
                Badge::new(status_label)
                    .variant(BadgeVariant::Subtle)
                    .build(k),
            );
        }

        comments_col = comments_col.child(
            col()
                .key(format!("thread-{}-c-{idx}", thread.id))
                .w_full()
                .gap(4.0)
                .child(hdr)
                .child(
                    text(comment.body.clone())
                        .font(k.ty.body)
                        .color(c.text_base)
                        .wrap(),
                ),
        );
    }

    let card = col()
        .key(format!("ann-thread-{}", thread.id))
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_base)
        .child(comments_col);

    col().w_full().px(16.0).py(6.0).fill(c.bg_base).child(card)
}

fn render_finding_card(k: &Kit, s: &AppState, finding: &ReviewFinding) -> El {
    let c = &k.c;
    let (_, _, border_col) = severity_colors(k, finding.severity);
    let is_publishing = s.publishing_finding_ids.contains(&finding.id);
    let is_editing = matches!(
        &s.inline_composer,
        Some(InlineComposerTarget::EditFinding { finding_id }) if finding_id == &finding.id
    );

    let confidence_pct = (finding.confidence.clamp(0.0, 1.0) * 100.0).round() as u32;
    let publishable = can_manually_publish_finding(finding);

    let mut header = row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(8.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(icon(&icons::BRAIN, 15.0).color(c.text_accent))
                .child(severity_pill(k, finding.severity))
                .child(
                    text(finding.title.clone())
                        .font(k.ty.ui_medium)
                        .color(c.text_base)
                        .truncate(),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    Badge::new(format!("{confidence_pct}% confidence"))
                        .variant(BadgeVariant::Subtle)
                        .build(k),
                )
                .children(if finding.is_published() {
                    Some(
                        Badge::new("Published")
                            .variant(BadgeVariant::Accent)
                            .build(k),
                    )
                } else {
                    None
                }),
        );

    if let Some(url) = finding
        .publication
        .as_ref()
        .and_then(|p| p.comment_url.clone())
    {
        header = header.child(
            Button::new("View on GitHub")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press_tx(move |_: &mut AppState, tx: &mut Tx| {
                    let _ = tx.open_url(&url);
                })
                .build(k),
        );
    }

    let mut card = col()
        .key(format!("ann-finding-{}", finding.id))
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, border_col)
        .child(header)
        .child(
            Markdown::new(&finding.body)
                .selectable(true)
                .scroll_wide(true)
                .build(k),
        );

    if let Some(fix) = finding
        .fix_suggestion
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        card = card.child(
            col()
                .w_full()
                .padding(10.0)
                .gap(4.0)
                .radius(k.radius.sm)
                .fill(c.layer_02)
                .border(0.5, c.border_weak)
                .child(
                    text("Suggested fix")
                        .font(k.ty.small_medium)
                        .color(c.success.fg),
                )
                .child(
                    text(fix.to_string())
                        .font(mono_small(k))
                        .color(c.text_base)
                        .wrap(),
                ),
        );
    }

    if is_editing {
        let f_id = finding.id.clone();
        let f_id_draft = finding.id.clone();
        let f_id_discard = finding.id.clone();
        card = card
            .child(
                TextArea::new(&s.inline_comment_edit)
                    .label("Edit inline comment before publishing")
                    .rows(3)
                    .width(None)
                    .on_edit(|s: &mut AppState| &mut s.inline_comment_edit)
                    .build(k)
                    .key(format!("edit-finding-textarea-{}", finding.id)),
            )
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .flex_wrap()
                    .child(
                        Button::new("Save Draft")
                            .variant(ButtonVariant::Neutral)
                            .control_size(ControlSize::Small)
                            .disabled(is_publishing)
                            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                                let edited = s.inline_comment_edit.text.clone();
                                s.save_finding_comment(&f_id_draft, edited, tx);
                            })
                            .build(k)
                            .key(format!("save-draft-finding-{}", finding.id)),
                    )
                    .child(
                        Button::new(if is_publishing {
                            "Publishing..."
                        } else {
                            "Publish Edited Comment"
                        })
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .disabled(is_publishing)
                        .on_press(move |s: &mut AppState| {
                            let edited = s.inline_comment_edit.text.trim().to_string();
                            s.trigger_publish_finding(&f_id, Some(edited));
                        })
                        .build(k)
                        .key(format!("confirm-edit-publish-{}", finding.id)),
                    )
                    .child(
                        Button::new("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut AppState| {
                                s.inline_composer = None;
                            })
                            .build(k)
                            .key(format!("cancel-edit-publish-{}", finding.id)),
                    )
                    .child(
                        Button::new("Discard")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .disabled(is_publishing)
                            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                                s.discard_finding(&f_id_discard, tx);
                            })
                            .build(k)
                            .key(format!("discard-finding-{}", finding.id)),
                    ),
            );
    } else if !finding.is_published() {
        let mut actions = row().gap(8.0).center_y().flex_wrap();
        if publishable {
            let f_id_pub = finding.id.clone();
            let f_id_edit = finding.id.clone();
            let initial_comment = finding.comment_body().to_string();
            actions = actions
                .child(
                    Button::new(if is_publishing {
                        "Publishing..."
                    } else {
                        "Publish Inline Comment"
                    })
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Small)
                    .disabled(is_publishing)
                    .on_press(move |s: &mut AppState| {
                        s.trigger_publish_finding(&f_id_pub, None);
                    })
                    .build(k)
                    .key(format!("publish-finding-{}", finding.id)),
                )
                .child(
                    Button::new("Edit Comment")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .disabled(is_publishing)
                        .on_press(move |s: &mut AppState| {
                            s.inline_comment_edit = TextEdit::new(initial_comment.clone());
                            s.inline_composer = Some(InlineComposerTarget::EditFinding {
                                finding_id: f_id_edit.clone(),
                            });
                        })
                        .build(k)
                        .key(format!("edit-finding-{}", finding.id)),
                );
        }
        let f_id_discard = finding.id.clone();
        actions = actions.child(
            Button::new("Discard")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .disabled(is_publishing)
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.discard_finding(&f_id_discard, tx);
                })
                .build(k)
                .key(format!("discard-finding-{}", finding.id)),
        );
        card = card.child(actions);
    }

    col().w_full().px(16.0).py(6.0).fill(c.bg_base).child(card)
}

fn render_composer_card(k: &Kit, s: &AppState, a: &Annotation) -> El {
    let c = &k.c;
    let range_label = match &s.inline_composer {
        Some(InlineComposerTarget::NewComment { range, .. }) => {
            let start = range.start.line.min(range.end.line);
            let end = range.start.line.max(range.end.line);
            if end > start {
                format!("Lines {start}–{end}")
            } else {
                format!("Line {end}")
            }
        }
        _ => format!("Line {}", a.at.line),
    };

    let card = col()
        .key("inline-comment-composer")
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_focus)
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(8.0)
                .center_y()
                .justify_between()
                .child(
                    row()
                        .gap(6.0)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .center_y()
                        .child(icon(&icons::COMMENT, 14.0).color(c.text_accent))
                        .child(
                            text(format!("New GitHub Inline Comment · {range_label}"))
                                .font(k.ty.ui_medium)
                                .color(c.text_base)
                                .grow(1.0)
                                .min_w(0.0)
                                .wrap(),
                        ),
                )
                .child(
                    text("Posts directly to PR on GitHub")
                        .font(k.ty.small)
                        .color(c.text_faint),
                ),
        )
        .child(
            TextArea::new(&s.inline_comment_edit)
                .placeholder("Write an inline review comment (Markdown & ```suggestion blocks supported)...")
                .rows(3)
                .width(None)
                .on_edit(|s: &mut AppState| &mut s.inline_comment_edit)
                .build(k)
                .key("composer-textarea"),
        )
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    Button::new(if s.inline_submitting {
                        "Posting..."
                    } else {
                        "Post Inline Comment"
                    })
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Small)
                    .disabled(
                        s.inline_submitting || s.inline_comment_edit.text.trim().is_empty(),
                    )
                    .on_press(|s: &mut AppState| {
                        s.trigger_publish_custom_inline_comment();
                    })
                    .build(k)
                    .key("composer-submit"),
                )
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| {
                            s.inline_composer = None;
                            s.diff.set_selection(None);
                            s.rebuild_diff_annotations();
                        })
                        .build(k)
                        .key("composer-cancel"),
                ),
        );

    col().w_full().px(16.0).py(6.0).fill(c.bg_base).child(card)
}
