use rune::{col, icon, row, text, El, TextEdit, Tx};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    SegmentedControl, TextArea,
};
use rune_theme_opencode::icons;

use crate::model::{ReviewContextMode, ReviewFinding, ReviewSeverity, ReviewSubmitEvent};
use crate::policy::{
    get_review_submission_policy, is_publishable_finding, ReviewSubmissionPolicyInput,
};
use crate::state::{ActiveModal, AppState, FindingFilter};
use crate::view::{mono_small, scroll_y, severity_colors, severity_pill, verdict_pill};

pub fn view(s: &AppState, k: &Kit, _layer: &mut Vec<El>) -> El {
    let c = &k.c;
    let Some(pr) = &s.active_pr else {
        return col();
    };

    let Some(review) = &s.active_review else {
        let is_generating = s.review_generating_key.is_some();
        let mut empty_col = col()
            .key("review-tab-empty")
            .w_full()
            .h_full()
            .center()
            .padding(24.0)
            .gap(12.0)
            .child(icon(&icons::BRAIN, 28.0).color(c.icon_muted))
            .child(
                text(if is_generating {
                    "Generating AI review..."
                } else {
                    "No AI review generated for this pull request yet"
                })
                .font(k.ty.body_medium)
                .color(c.text_base),
            )
            .child(
                text(format!(
                    "Active agent: {} · Language: {} · Codebase: {}",
                    s.settings.code_agent.label(),
                    s.settings.review_language.label(),
                    if s.settings.enable_local_codebase {
                        "Worktree"
                    } else {
                        "Diff only"
                    }
                ))
                .font(k.ty.small)
                .color(c.text_muted),
            );

        if let Some(err) = &s.review_generation_error {
            empty_col = empty_col.child(
                col()
                    .key("review-empty-error")
                    .w(480.0)
                    .padding(12.0)
                    .gap(4.0)
                    .radius(k.radius.md)
                    .fill(c.danger.bg)
                    .border(1.0, c.danger.border)
                    .child(
                        text("Previous review generation failed")
                            .font(k.ty.small_medium)
                            .color(c.danger.fg),
                    )
                    .child(text(err.clone()).font(k.ty.small).color(c.text_base).wrap()),
            );
        }

        let mut action_row = row().gap(8.0).center_y().child(
            Button::new(if is_generating {
                "Streaming Review..."
            } else {
                "Run AI Review Now"
            })
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Regular)
            .icon(&icons::BRAIN)
            .disabled(is_generating)
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.start_generate_review(tx);
            })
            .build(k)
            .key("empty-run-review-btn"),
        );

        if is_generating {
            if let Some(last) = s.review_transcript.last() {
                empty_col = empty_col.child(
                    text(format!("{} ({} bytes received)", last.text, s.review_stream_bytes))
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                );
            }
            action_row = action_row.child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Regular)
                    .icon(k.glyph.close)
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.cancel_generate_review(tx))
                    .build(k)
                    .key("empty-cancel-review-btn"),
            );
        }

        return empty_col.child(action_row);
    };

    let mut content = col()
        .key("review-tab-content")
        .w_full()
        .max_w(920.0)
        .padding(20.0)
        .gap(16.0);

    // 1. Stale review warning if HEAD SHA changed
    if !review.reviewed_head_sha.is_empty()
        && !pr.head_sha.is_empty()
        && review.reviewed_head_sha != pr.head_sha
    {
        let stale_banner = row()
            .key("stale-review-banner")
            .w_full()
            .padding(12.0)
            .gap(10.0)
            .radius(k.radius.md)
            .fill(c.warning.bg)
            .border(1.0, c.warning.border)
            .center_y()
            .justify_between()
            .flex_wrap()
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(icon(&icons::WARNING, 16.0).color(c.warning.fg))
                    .child(
                        text(format!(
                            "New commits pushed since this review ({} → {}). Re-run to analyze latest changes.",
                            &review.reviewed_head_sha[..review.reviewed_head_sha.len().min(7)],
                            pr.short_head_sha()
                        ))
                        .font(k.ty.ui)
                        .color(c.warning.fg)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                    ),
            )
            .child(
                Button::new("Re-run Review")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.start_generate_review(tx))
                    .build(k)
                    .key("stale-rerun-btn"),
            );
        content = content.child(stale_banner);
    }

    if let Some(err) = &s.review_generation_error {
        content = content.child(
            row()
                .key("review-gen-error-banner")
                .w_full()
                .padding(12.0)
                .gap(10.0)
                .radius(k.radius.md)
                .fill(c.danger.bg)
                .border(1.0, c.danger.border)
                .center_y()
                .child(icon(&icons::WARNING, 16.0).color(c.danger.fg))
                .child(
                    text(format!("Last AI review generation failed: {err}"))
                        .font(k.ty.small)
                        .color(c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }

    if review.diff_was_truncated {
        content = content.child(
            row()
                .key("diff-truncated-banner")
                .w_full()
                .padding(12.0)
                .gap(10.0)
                .radius(k.radius.md)
                .fill(c.warning.bg)
                .border(1.0, c.warning.border)
                .center_y()
                .child(icon(&icons::WARNING, 16.0).color(c.warning.fg))
                .child(
                    text("Large PR diff exceeded the AI context limit and was truncated. Findings cover only the analyzed prefix of changed files.")
                        .font(k.ty.small)
                        .color(c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }

    // 2. Verdict & Summary Card
    let summary_card = col()
        .key("review-verdict-card")
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_base)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .flex_wrap()
                .gap(8.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(verdict_pill(k, review.verdict_recommendation))
                        .child(severity_pill(k, review.severity))
                        .child(
                            Badge::new(review.model_label.clone())
                                .variant(BadgeVariant::Subtle)
                                .build(k),
                        )
                        .children(review.context_mode.map(|mode| {
                            let variant = match mode {
                                ReviewContextMode::LocalWorktree => BadgeVariant::Accent,
                                ReviewContextMode::CachedCloneWorktree => BadgeVariant::Subtle,
                                ReviewContextMode::DiffOnly => BadgeVariant::Neutral,
                            };
                            Badge::new(mode.label())
                                .variant(variant)
                                .build(k)
                                .key("review-context-mode-badge")
                        }))
                        .child(
                            text(format!(
                                "SHA {}",
                                &review.reviewed_head_sha
                                    [..review.reviewed_head_sha.len().min(7)]
                            ))
                            .font(mono_small(k))
                            .color(c.text_faint),
                        ),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(
                            Button::new("Export .md")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .icon(&icons::DOWNLOAD)
                                .on_press(|s: &mut AppState| s.trigger_export_review())
                                .build(k)
                                .key("review-export-btn"),
                        )
                        .child(
                            Button::new("Regenerate")
                                .variant(ButtonVariant::Neutral)
                                .control_size(ControlSize::Small)
                                .icon(&icons::REFRESH)
                                .disabled(s.review_generating_key.is_some())
                                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                                    s.start_generate_review(tx);
                                })
                                .build(k)
                                .key("review-regenerate-btn"),
                        ),
                ),
        )
        .child(
            text(review.summary.clone())
                .font(k.ty.body)
                .color(c.text_base)
                .wrap(),
        );

    content = content.child(summary_card);

    // 3. Submit Review to GitHub Card (single-pass finding tallies)
    let mut actionable_count = 0usize;
    let mut unpublished_actionable = 0usize;
    let mut critical_high_count = 0usize;
    let mut published_count = 0usize;
    for f in &review.findings {
        let publishable = is_publishable_finding(f);
        let published = f.is_published();
        if publishable {
            actionable_count += 1;
            if !published {
                unpublished_actionable += 1;
            }
        }
        if matches!(f.severity, ReviewSeverity::Critical | ReviewSeverity::High) {
            critical_high_count += 1;
        }
        if published {
            published_count += 1;
        }
    }
    let policy = get_review_submission_policy(ReviewSubmissionPolicyInput {
        verdict: Some(review.verdict_recommendation),
        findings: &review.findings,
        body: &s.review_body_edit.text,
        unpublished_publishable_findings_count: unpublished_actionable,
        submitting_review: s.submitting_review,
        current_username: s.auth.username.as_deref(),
        detail: Some(pr),
        reviewed_head_sha: Some(review.reviewed_head_sha.as_str()),
    });

    let mut reason_col = col().gap(2.0).grow(1.0).min_w(0.0);
    match (
        policy.approve_disabled_reason.as_deref(),
        policy.request_changes_disabled_reason.as_deref(),
    ) {
        (Some(a), Some(r)) if a == r => {
            reason_col = reason_col.child(
                text(a.to_string())
                    .font(k.ty.small)
                    .color(c.text_faint)
                    .wrap(),
            );
        }
        (a, r) => {
            if let Some(a) = a {
                reason_col = reason_col.child(
                    text(format!("Approve: {a}"))
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .wrap(),
                );
            }
            if let Some(r) = r {
                reason_col = reason_col.child(
                    text(format!("Request Changes: {r}"))
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .wrap(),
                );
            }
            if a.is_none() && r.is_none() {
                reason_col = reason_col.child(
                    text("Reviews are never submitted without your explicit confirmation.")
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .wrap(),
                );
            }
        }
    }

    let submit_card = col()
        .key("review-submit-card")
        .w_full()
        .padding(16.0)
        .gap(10.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_weak)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .flex_wrap()
                .gap(8.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(icon(&icons::GITHUB, 16.0).color(c.icon_base))
                        .child(
                            text("Submit Review to GitHub")
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        ),
                )
                .child(
                    text(if unpublished_actionable > 0 {
                        format!(
                            "{unpublished_actionable} unpublished actionable finding(s) will be bundled with Request Changes"
                        )
                    } else {
                        "All actionable findings published or none pending".to_string()
                    })
                    .font(k.ty.small)
                    .color(c.text_muted)
                    .wrap(),
                ),
        )
        .child(
            TextArea::new(&s.review_body_edit)
                .label("Top-level GitHub review comment")
                .placeholder("Optional top-level summary comment for GitHub...")
                .rows(3)
                .width(None)
                .on_edit(|s: &mut AppState| &mut s.review_body_edit)
                .build(k)
                .key("review-submit-body-input"),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .flex_wrap()
                .gap(8.0)
                .child(reason_col)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            Button::new("Approve PR")
                                .variant(ButtonVariant::Neutral)
                                .control_size(ControlSize::Regular)
                                .icon(&icons::CHECK)
                                .disabled(!policy.can_approve || s.submitting_review)
                                .on_press(|s: &mut AppState| {
                                    s.modal = ActiveModal::ConfirmSubmitReview {
                                        event: ReviewSubmitEvent::Approve,
                                    };
                                })
                                .build(k)
                                .key("btn-approve-pr"),
                        )
                        .child(
                            Button::new("Request Changes")
                                .variant(ButtonVariant::Submit)
                                .control_size(ControlSize::Regular)
                                .disabled(!policy.can_request_changes || s.submitting_review)
                                .on_press(|s: &mut AppState| {
                                    s.modal = ActiveModal::ConfirmSubmitReview {
                                        event: ReviewSubmitEvent::RequestChanges,
                                    };
                                })
                                .build(k)
                                .key("btn-request-changes-pr"),
                        ),
                ),
        );

    content = content.child(submit_card);

    // 4. Findings Filter & Cards
    let filter_labels = [
        format!("All ({})", review.findings.len()),
        format!("Actionable ({actionable_count})"),
        format!("Critical & High ({critical_high_count})"),
        format!("Published ({published_count})"),
    ];
    let selected_filter = match s.finding_filter {
        FindingFilter::All => Some(0),
        FindingFilter::Actionable => Some(1),
        FindingFilter::CriticalHigh => Some(2),
        FindingFilter::Published => Some(3),
    };

    let filter_bar = row()
        .w_full()
        .center_y()
        .justify_between()
        .flex_wrap()
        .gap(8.0)
        .child(
            text("Review Findings")
                .font(k.ty.ui_medium)
                .color(c.text_base),
        )
        .child(
            SegmentedControl::new(&filter_labels, selected_filter)
                .label("Filter findings")
                .fit()
                .on_pick(|s: &mut AppState, idx, _| {
                    s.finding_filter = match idx {
                        1 => FindingFilter::Actionable,
                        2 => FindingFilter::CriticalHigh,
                        3 => FindingFilter::Published,
                        _ => FindingFilter::All,
                    };
                })
                .build(k)
                .key("findings-filter-segmented"),
        );

    content = content.child(filter_bar);

    let filtered_findings: Vec<&ReviewFinding> = review
        .findings
        .iter()
        .filter(|f| match s.finding_filter {
            FindingFilter::All => true,
            FindingFilter::Actionable => is_publishable_finding(f),
            FindingFilter::CriticalHigh => {
                matches!(f.severity, ReviewSeverity::Critical | ReviewSeverity::High)
            }
            FindingFilter::Published => f.is_published(),
        })
        .collect();

    if filtered_findings.is_empty() {
        content = content.child(
            col()
                .w_full()
                .padding(20.0)
                .radius(k.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_weak)
                .center()
                .child(
                    text("No findings match the selected filter.")
                        .font(k.ty.ui)
                        .color(c.text_muted),
                ),
        );
    } else {
        for finding in filtered_findings {
            content = content.child(render_review_finding_card(s, finding, k));
        }
    }

    scroll_y(col().w_full().items_center().child(content))
        .key("review-tab-scroll")
        .w_full()
        .h_full()
        .min_h(0.0)
}

fn render_review_finding_card(s: &AppState, finding: &ReviewFinding, k: &Kit) -> El {
    let c = &k.c;
    let (_, _, border_col) = severity_colors(k, finding.severity);
    let confidence_pct = (finding.confidence.clamp(0.0, 1.0) * 100.0).round() as u32;
    let is_publishing = s.publishing_finding_ids.contains(&finding.id);
    let publishable = is_publishable_finding(finding);

    let f_id_jump = finding.id.clone();
    let f_id_pub = finding.id.clone();
    let is_editing = matches!(&s.review_finding_edit, Some((id, _)) if id == &finding.id);

    let mut actions = row().gap(6.0).center_y();
    if !finding.file_path.is_empty() {
        actions = actions.child(
            Button::new(finding.location_label())
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .icon(&icons::CODE)
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.jump_to_finding_in_diff(&f_id_jump, tx);
                })
                .build(k)
                .key(format!("jump-diff-{}", finding.id)),
        );
    }

    if finding.is_published() {
        actions = actions.child(
            Badge::new("Published")
                .variant(BadgeVariant::Accent)
                .build(k),
        );
        if let Some(url) = finding
            .publication
            .as_ref()
            .and_then(|p| p.comment_url.clone())
        {
            actions = actions.child(
                IconButton::new(&icons::SQUARE_ARROW_TOP_RIGHT)
                    .variant(IconButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .help("Open comment on GitHub")
                    .on_press_tx(move |_: &mut AppState, tx: &mut Tx| {
                        let _ = tx.open_url(&url);
                    })
                    .build(k),
            );
        }
    } else {
        if publishable && !is_editing {
            let f_id_edit = finding.id.clone();
            let initial_comment = finding.comment_body().to_string();
            actions = actions
                .child(
                    Button::new(if is_publishing {
                        "Publishing..."
                    } else {
                        "Publish Inline"
                    })
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Small)
                    .disabled(is_publishing)
                    .on_press(move |s: &mut AppState| {
                        s.trigger_publish_finding(&f_id_pub, None);
                    })
                    .build(k)
                    .key(format!("review-tab-pub-{}", finding.id)),
                )
                .child(
                    Button::new("Edit")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .disabled(is_publishing)
                        .on_press(move |s: &mut AppState| {
                            s.review_finding_edit =
                                Some((f_id_edit.clone(), TextEdit::new(initial_comment.clone())));
                        })
                        .build(k)
                        .key(format!("review-tab-edit-{}", finding.id)),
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
                .key(format!("review-tab-discard-{}", finding.id)),
        );
    }

    let mut card = col()
        .key(format!("review-card-{}", finding.id))
        .w_full()
        .padding(14.0)
        .gap(10.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, border_col)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .flex_wrap()
                .gap(8.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(severity_pill(k, finding.severity))
                        .child(
                            text(finding.title.clone())
                                .font(k.ty.ui_medium)
                                .color(c.text_base)
                                .grow(1.0)
                                .min_w(0.0)
                                .wrap(),
                        )
                        .child(
                            Badge::new(format!("{confidence_pct}%"))
                                .variant(BadgeVariant::Subtle)
                                .build(k),
                        ),
                )
                .child(actions),
        )
        .child(
            text(finding.body.clone())
                .font(k.ty.body)
                .color(c.text_base)
                .wrap(),
        );

    if is_editing
        && let Some((_, edit_state)) = &s.review_finding_edit
    {
        let f_id_draft = finding.id.clone();
        let f_id_send = finding.id.clone();
        card = card.child(
            col()
                .w_full()
                .gap(8.0)
                .child(
                    TextArea::new(edit_state)
                        .label("Edit inline GitHub comment")
                        .rows(3)
                        .width(None)
                        .on_edit(|s: &mut AppState| {
                            s.review_finding_edit
                                .as_mut()
                                .map(|(_, ed)| ed)
                                .unwrap_or(&mut s.inline_comment_edit)
                        })
                        .build(k)
                        .key(format!("review-finding-editor-{}", finding.id)),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            Button::new("Save Draft")
                                .variant(ButtonVariant::Neutral)
                                .control_size(ControlSize::Small)
                                .disabled(is_publishing)
                                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                                    let edited = s
                                        .review_finding_edit
                                        .as_ref()
                                        .map(|(_, ed)| ed.text.clone())
                                        .unwrap_or_default();
                                    s.save_finding_comment(&f_id_draft, edited, tx);
                                })
                                .build(k)
                                .key(format!("review-finding-save-{}", finding.id)),
                        )
                        .child(
                            Button::new(if is_publishing {
                                "Publishing..."
                            } else {
                                "Save & Publish"
                            })
                            .variant(ButtonVariant::Submit)
                            .control_size(ControlSize::Small)
                            .disabled(is_publishing)
                            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                                let edited = s
                                    .review_finding_edit
                                    .as_ref()
                                    .map(|(_, ed)| ed.text.trim().to_string())
                                    .unwrap_or_default();
                                if s.save_finding_comment_by_id(&f_id_send, edited.clone()).is_ok() {
                                    s.trigger_publish_finding(&f_id_send, Some(edited));
                                } else {
                                    s.save_finding_comment(&f_id_send, edited, tx);
                                }
                            })
                            .build(k)
                            .key(format!("review-finding-publish-{}", finding.id)),
                        )
                        .child(
                            Button::new("Cancel")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .on_press(|s: &mut AppState| {
                                    s.review_finding_edit = None;
                                })
                                .build(k)
                                .key(format!("review-finding-cancel-{}", finding.id)),
                        ),
                ),
        );
    } else if let Some(draft) = finding
        .suggested_comment_body
        .as_deref()
        .filter(|d| !d.trim().is_empty() && d.trim() != finding.body.trim())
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
                    text("GitHub comment draft")
                        .font(k.ty.small_medium)
                        .color(c.text_muted),
                )
                .child(
                    text(draft.to_string())
                        .font(k.ty.small)
                        .color(c.text_base)
                        .wrap(),
                ),
        );
    }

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

    card
}
