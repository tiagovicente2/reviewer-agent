use rune::{col, icon, row, text, El, TextEdit, Tx};
use rune_kit::diff::{FileDiff, LineKind};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    SegmentedControl, TextArea,
};
use rune_theme_opencode::icons;

use crate::model::{
    FollowUpOrigin, FollowUpRole, FollowUpTarget, RemoteReviewStatus, ReviewFinding,
    ReviewSeverity, ReviewSubmitEvent, TranscriptKind,
};
use crate::policy::{
    get_review_submission_policy, is_publishable_finding, ReviewSubmissionPolicyInput,
};
use crate::state::{find_file_index, ActiveModal, AppState, FindingFilter};
use crate::view::settings::{remote_review_pill, tone_pill};
use crate::view::{mono_small, scroll_y, severity_colors, severity_pill, verdict_pill};

pub fn view(s: &AppState, k: &Kit, _layer: &mut Vec<El>) -> El {
    let c = &k.c;
    let Some(pr) = &s.active_pr else {
        return col();
    };

    let Some(review) = &s.active_review else {
        let is_generating = s.review_generating_key.is_some();
        let remote_busy = s.active_pr_remote_status.is_in_progress();
        let mut empty_col = col()
            .key("review-tab-empty")
            .w_full()
            .h_full()
            .center()
            .padding(24.0)
            .gap(12.0)
            .child(icon(&icons::BRAIN, 28.0).color(c.icon_muted))
            .children(remote_review_pill(k, s.active_pr_remote_status))
            .child(
                text(if is_generating {
                    "Generating AI review..."
                } else if s.active_pr_remote_status == RemoteReviewStatus::Reviewing {
                    "Remote server is pre-reviewing this pull request..."
                } else if s.active_pr_remote_status == RemoteReviewStatus::Queued {
                    "Queued for pre-review on remote server..."
                } else {
                    "No AI review generated for this pull request yet"
                })
                .font(k.ty.body_medium)
                .color(c.text_base),
            )
            .child(
                text(if !is_generating && remote_busy {
                    if s.active_pr_remote_status == RemoteReviewStatus::Queued {
                        "Waiting for an available worker on the remote server".to_string()
                    } else {
                        "Inspecting repository on remote pre-review server".to_string()
                    }
                } else {
                    format!(
                        "Active agent: {} · Language: {} · Codebase: {}",
                        s.settings.code_agent.label(),
                        s.settings.review_language.label(),
                        if s.settings.enable_local_codebase {
                            "Worktree"
                        } else {
                            "Diff only"
                        }
                    )
                })
                .font(k.ty.small)
                .color(c.text_muted),
            );

        if is_generating || remote_busy {
            let total_steps = s.review_transcript.len();
            let header_label = if is_generating && s.review_stream_bytes > 0 {
                format!(
                    "Live activity · {total_steps} step(s) · {} bytes",
                    s.review_stream_bytes
                )
            } else if total_steps > 0 {
                format!("Live activity · {total_steps} step(s)")
            } else if s.active_pr_remote_status == RemoteReviewStatus::Queued && !is_generating {
                "Waiting in server queue...".to_string()
            } else {
                "Starting review session...".to_string()
            };

            let mut progress_card = col()
                .key("review-live-progress")
                .w(520.0)
                .padding(12.0)
                .gap(8.0)
                .radius(k.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_weak)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .justify_between()
                        .gap(8.0)
                        .child(
                            text(header_label)
                                .font(k.ty.small_medium)
                                .color(c.text_base),
                        )
                        .child(
                            Button::new(if s.activity_drawer_open {
                                "Hide log"
                            } else {
                                "Full log"
                            })
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut AppState| {
                                s.activity_drawer_open = !s.activity_drawer_open;
                            })
                            .build(k)
                            .key("empty-toggle-log-btn"),
                        ),
                );

            if s.review_transcript.is_empty() {
                progress_card = progress_card.child(
                    text("Waiting for agent tool calls and analysis events...")
                        .font(mono_small(k))
                        .color(c.text_faint),
                );
            } else {
                let start = s.review_transcript.len().saturating_sub(6);
                let mut rows = col().w_full().gap(4.0);
                for (offset, entry) in s.review_transcript[start..].iter().enumerate() {
                    let (tag, tag_color) = match &entry.kind {
                        TranscriptKind::Prompt => ("PROMPT", c.info.fg),
                        TranscriptKind::Status => ("STATUS", c.text_muted),
                        TranscriptKind::Thought => ("THINK", c.text_accent),
                        TranscriptKind::Check { .. } => ("CHECK", c.success.fg),
                        TranscriptKind::Finding { .. } => ("FINDING", c.warning.fg),
                        TranscriptKind::Summary => ("SUMMARY", c.success.fg),
                        TranscriptKind::Output => ("OUTPUT", c.text_muted),
                    };
                    rows = rows.child(
                        row()
                            .key(format!("live-step-{}", start + offset))
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(
                                text(tag)
                                    .font(mono_small(k))
                                    .color(tag_color)
                                    .w(54.0),
                            )
                            .child(
                                text(entry.text.clone())
                                    .font(mono_small(k))
                                    .color(c.text_muted)
                                    .truncate()
                                    .grow(1.0)
                                    .min_w(0.0),
                            ),
                    );
                }
                progress_card = progress_card.child(rows);
            }
            empty_col = empty_col.child(progress_card);
        }

        if let Some(err) = s
            .review_generation_error
            .as_ref()
            .or(s.active_pr_remote_review_error.as_ref())
        {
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

        let mut action_row = row().gap(8.0).flex_wrap().center_y().child(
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

        if s.is_remote_configured() {
            action_row = action_row.child(
                Button::new(if remote_busy {
                    "Pre-reviewing on Server..."
                } else {
                    "Pre-review on Server"
                })
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .icon(&icons::SERVER)
                .disabled(remote_busy)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.trigger_remote_rereview(tx);
                })
                .build(k)
                .key("empty-remote-rereview-btn"),
            );
        }

        if is_generating {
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
        .padding(18.0)
        .gap(14.0);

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
    let mut top_pills = row()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(verdict_pill(k, review.verdict_recommendation))
        .child(severity_pill(k, review.severity));
    if let Some(remote_pill) = remote_review_pill(k, s.active_pr_remote_status) {
        top_pills = top_pills.child(remote_pill.key("review-remote-status-badge"));
    }

    let mut summary_meta_row = row().w_full().gap(8.0).center_y().flex_wrap();
    if !review.model_label.trim().is_empty() {
        summary_meta_row = summary_meta_row.child(
            text(review.model_label.clone())
                .font(k.ty.small)
                .color(c.text_muted),
        );
    }
    if !review.reviewed_head_sha.is_empty() {
        if !review.model_label.trim().is_empty() {
            summary_meta_row = summary_meta_row.child(
                text("·").font(k.ty.small).color(c.text_faint),
            );
        }
        summary_meta_row = summary_meta_row.child(
            text(format!(
                "SHA {}",
                &review.reviewed_head_sha[..review.reviewed_head_sha.len().min(7)]
            ))
            .font(mono_small(k))
            .color(c.text_faint)
            .key("review-context-mode-badge"),
        );
    }

    let mut summary_header = row()
        .w_full()
        .center_y()
        .justify_between()
        .flex_wrap()
        .gap(8.0)
        .child(top_pills);
    if s.is_remote_configured() {
        summary_header = summary_header.child(
            Button::new("Run Locally")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .icon(&icons::REFRESH)
                .disabled(s.review_generating_key.is_some())
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.start_generate_review(tx);
                })
                .build(k)
                .key("review-regenerate-btn"),
        );
    }

    let summary_card = col()
        .key("review-verdict-card")
        .w_full()
        .padding(16.0)
        .gap(10.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_base)
        .child(summary_header)
        .child(summary_meta_row)
        .child(
            text(review.summary.clone())
                .font(k.ty.body)
                .color(c.text_base)
                .wrap(),
        );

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

    let mut reason_col = col().w_full().gap(2.0);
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
                    text("Reviews are never submitted without your confirmation.")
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
        .padding(14.0)
        .gap(10.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_weak)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(icon(&icons::GITHUB, 15.0).color(c.icon_base))
                        .child(
                            text("Submit Review to GitHub")
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        ),
                )
                .child(
                    text(if unpublished_actionable > 0 {
                        format!(
                            "{unpublished_actionable} unpublished finding(s) will be bundled with Request Changes"
                        )
                    } else {
                        "Ready to submit top-level review".to_string()
                    })
                    .font(k.ty.small)
                    .color(c.text_muted)
                    .wrap(),
                ),
        )
        .child(
            TextArea::new(&s.review_body_edit)
                .label("Review comment for GitHub")
                .placeholder("Optional top-level comment for GitHub...")
                .rows(4)
                .width(None)
                .on_edit(|s: &mut AppState| &mut s.review_body_edit)
                .build(k)
                .key("review-submit-body-input"),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .flex_wrap()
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
        )
        .child(reason_col);

    // 4. Findings Filter & Cards
    let filter_labels = [
        format!("All ({})", review.findings.len()),
        format!("Actionable ({actionable_count})"),
        format!("High+ ({critical_high_count})"),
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

    let mut left_col = col()
        .key("review-main-column")
        .grow(1.0)
        .min_w(0.0)
        .gap(14.0)
        .child(summary_card)
        .child(filter_bar);

    if filtered_findings.is_empty() {
        left_col = left_col.child(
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
            left_col = left_col.child(render_review_finding_card(s, finding, k));
        }
    }

    let right_rail = col()
        .key("review-action-rail")
        .w(320.0)
        .gap(14.0)
        .child(submit_card)
        .child(render_followup_card(s, k));

    content = content.child(
        row()
            .key("review-two-column-body")
            .w_full()
            .gap(16.0)
            .items_start()
            .child(left_col)
            .child(right_rail),
    );

    scroll_y(content)
        .key("review-tab-scroll")
        .w_full()
        .h_full()
        .min_h(0.0)
}

fn render_followup_card(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let target_idx = match s.follow_up_target {
        FollowUpTarget::RemoteSession => Some(0),
        FollowUpTarget::LocalFork => Some(1),
    };
    let target_seg = SegmentedControl::new(&["Cloud", "Local"], target_idx)
        .label("Follow-up target")
        .fit()
        .on_pick(|s: &mut AppState, idx, _| {
            s.follow_up_target = match idx {
                1 => FollowUpTarget::LocalFork,
                _ => FollowUpTarget::RemoteSession,
            };
        })
        .build(k)
        .key("followup-target-segmented");

    let mut card = col()
        .key("review-followup-card")
        .w_full()
        .padding(16.0)
        .gap(12.0)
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
                        .child(icon(&icons::SPEECH_BUBBLE, 16.0).color(c.text_accent))
                        .child(
                            text("Ask AI")
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        )
                        .children((!s.active_follow_ups.is_empty()).then(|| {
                            Badge::new(format!("{}", s.active_follow_ups.len()))
                                .variant(BadgeVariant::Subtle)
                                .build(k)
                        })),
                )
                .child(target_seg),
        );

    if !s.active_follow_ups.is_empty() || s.follow_up_sending {
        let mut thread = col().key("followup-thread").w_full().gap(8.0);
        for (idx, msg) in s.active_follow_ups.iter().enumerate() {
            let is_user = msg.role == FollowUpRole::User;
            let origin_pill = match msg.origin {
                FollowUpOrigin::Remote => tone_pill(k, "Cloud", &c.info),
                FollowUpOrigin::Local => tone_pill(k, "Local", &c.success),
            };
            thread = thread.child(
                col()
                    .key(format!("followup-msg-{idx}-{}", msg.id))
                    .w_full()
                    .padding(10.0)
                    .gap(6.0)
                    .radius(k.radius.sm)
                    .fill(if is_user { c.layer_02 } else { c.bg_base })
                    .border(0.5, c.border_weak)
                    .child(
                        row()
                            .w_full()
                            .center_y()
                            .justify_between()
                            .gap(8.0)
                            .child(
                                row()
                                    .gap(6.0)
                                    .center_y()
                                    .child(
                                        text(if is_user { "You" } else { "AI Reviewer" })
                                            .font(k.ty.small_medium)
                                            .color(if is_user {
                                                c.text_base
                                            } else {
                                                c.text_accent
                                            }),
                                    )
                                    .child(origin_pill),
                            )
                            .children((!msg.created_at.trim().is_empty()).then(|| {
                                text(msg.created_at.clone())
                                    .font(mono_small(k))
                                    .color(c.text_faint)
                            })),
                    )
                    .child(
                        text(msg.text.clone())
                            .font(k.ty.ui)
                            .color(c.text_base)
                            .wrap(),
                    ),
            );
        }

        if s.follow_up_sending {
            let status_line = s
                .follow_up_status
                .as_deref()
                .unwrap_or("Streaming response…");
            let mut live_box = col()
                .key("followup-streaming-box")
                .w_full()
                .padding(10.0)
                .gap(6.0)
                .radius(k.radius.sm)
                .fill(c.info.bg)
                .border(0.5, c.info.border)
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(icon(&icons::REFRESH, 12.0).color(c.info.fg))
                        .child(
                            text(status_line.to_string())
                                .font(k.ty.small_medium)
                                .color(c.info.fg)
                                .wrap(),
                        ),
                );
            if !s.follow_up_streaming_text.trim().is_empty() {
                live_box = live_box.child(
                    text(s.follow_up_streaming_text.clone())
                        .font(k.ty.ui)
                        .color(c.text_base)
                        .wrap(),
                );
            }
            thread = thread.child(live_box);
        }

        card = card.child(thread);
    }

    let placeholder = match s.follow_up_target {
        FollowUpTarget::RemoteSession => "Ask a follow-up question…",
        FollowUpTarget::LocalFork => "Ask using local repository files…",
    };

    let can_send = !s.follow_up_edit.text.trim().is_empty()
        && match s.follow_up_target {
            FollowUpTarget::RemoteSession => s.is_remote_configured(),
            FollowUpTarget::LocalFork => !s.follow_up_sending,
        };
    let send_label = if s.follow_up_sending && s.follow_up_target == FollowUpTarget::RemoteSession {
        "Steer Session"
    } else if s.follow_up_target == FollowUpTarget::LocalFork {
        "Ask Local"
    } else {
        "Ask Cloud"
    };

    let mut composer_actions = row().gap(8.0).center_y();
    if s.follow_up_sending {
        composer_actions = composer_actions.child(
            Button::new("Cancel")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .icon(k.glyph.close)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.cancel_follow_up(tx))
                .build(k)
                .key("followup-cancel-btn"),
        );
    }
    composer_actions = composer_actions.child(
        Button::new(send_label)
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Small)
            .icon(if s.follow_up_target == FollowUpTarget::LocalFork {
                &icons::FORK
            } else {
                &icons::SERVER
            })
            .disabled(!can_send)
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.send_follow_up(tx))
            .build(k)
            .key("followup-send-btn"),
    );

    card.child(
        TextArea::new(&s.follow_up_edit)
            .label("Follow-up prompt")
            .placeholder(placeholder)
            .rows(2)
            .width(None)
            .on_edit(|s: &mut AppState| &mut s.follow_up_edit)
            .build(k)
            .key("followup-composer-input"),
    )
    .child(row().w_full().center_y().justify_end().child(composer_actions))
}

struct ExcerptLine {
    kind: LineKind,
    line_no: Option<u32>,
    text: String,
    highlighted: bool,
}

struct DiffExcerpt {
    header: String,
    lines: Vec<ExcerptLine>,
    truncated: bool,
}

const MAX_EXCERPT_LINES: usize = 18;
const EXCERPT_CONTEXT: usize = 3;

fn extract_finding_diff_excerpt(
    files: &[FileDiff],
    finding: &ReviewFinding,
) -> Option<DiffExcerpt> {
    let file_idx = find_file_index(files, &finding.file_path)?;
    let file = files.get(file_idx)?;
    if file.binary || file.hunks.is_empty() {
        return None;
    }

    let range = match (finding.line_start, finding.line_end) {
        (Some(s), Some(e)) => Some((s.min(e), s.max(e))),
        (Some(s), None) => Some((s, s)),
        (None, Some(e)) => Some((e, e)),
        (None, None) => None,
    };

    let mut chosen_hunk = None;
    let mut match_span: Option<(usize, usize)> = None;

    if let Some((start, end)) = range {
        // 1. Exact overlap inside a hunk.
        for hunk in &file.hunks {
            let mut first = None;
            let mut last = None;
            for (idx, line) in hunk.lines.iter().enumerate() {
                let n = line.new.or(line.old);
                if let Some(n) = n
                    && n >= start
                    && n <= end
                {
                    if first.is_none() {
                        first = Some(idx);
                    }
                    last = Some(idx);
                }
            }
            if let (Some(f), Some(l)) = (first, last) {
                chosen_hunk = Some(hunk);
                match_span = Some((f, l));
                break;
            }
        }

        // 2. Nearest hunk within 25 lines if finding references adjacent context.
        if chosen_hunk.is_none() {
            let mut best: Option<(u32, &rune_kit::diff::Hunk)> = None;
            for hunk in &file.hunks {
                let h_start = hunk.new_start.max(1);
                let h_end = h_start.saturating_add(hunk.new_count.max(1));
                let dist = if end < h_start {
                    h_start - end
                } else {
                    start.saturating_sub(h_end)
                };
                if dist <= 25 && best.is_none_or(|(d, _)| dist < d) {
                    best = Some((dist, hunk));
                }
            }
            chosen_hunk = best.map(|(_, h)| h);
        }
    } else {
        chosen_hunk = file.hunks.first();
    }

    let hunk = chosen_hunk?;
    if hunk.lines.is_empty() {
        return None;
    }

    let (mut lo, mut hi) = match match_span {
        Some((f, l)) => (
            f.saturating_sub(EXCERPT_CONTEXT),
            (l + EXCERPT_CONTEXT + 1).min(hunk.lines.len()),
        ),
        None => (0, hunk.lines.len().min(12)),
    };

    let mut truncated = false;
    if hi - lo > MAX_EXCERPT_LINES {
        if let Some((f, _)) = match_span {
            lo = f.saturating_sub(2);
            hi = (lo + MAX_EXCERPT_LINES).min(hunk.lines.len());
        } else {
            hi = lo + MAX_EXCERPT_LINES;
        }
        truncated = true;
    }

    let lines = hunk.lines[lo..hi]
        .iter()
        .map(|line| {
            let line_no = line.new.or(line.old);
            let highlighted = match (range, line_no) {
                (Some((s, e)), Some(n)) => n >= s && n <= e,
                _ => false,
            };
            ExcerptLine {
                kind: line.kind,
                line_no,
                text: line.text.clone(),
                highlighted,
            }
        })
        .collect();

    Some(DiffExcerpt {
        header: hunk.header(),
        lines,
        truncated,
    })
}

fn render_finding_code_preview(
    s: &AppState,
    finding: &ReviewFinding,
    accent_border: rune::Color,
    k: &Kit,
) -> Option<El> {
    let c = &k.c;
    if let Some(excerpt) = extract_finding_diff_excerpt(s.diff.files(), finding) {
        let f_id_jump = finding.id.clone();
        let mut rows = col().w_full().py(4.0);
        for (idx, line) in excerpt.lines.iter().enumerate() {
            let (sign, sign_color, bg_opt) = match line.kind {
                LineKind::Added => ("+", c.success.fg, Some(c.success.bg)),
                LineKind::Removed => ("-", c.danger.fg, Some(c.danger.bg)),
                LineKind::Context => (" ", c.text_faint, None),
            };
            let num_str = line
                .line_no
                .map(|n| format!("{n:>4}"))
                .unwrap_or_else(|| "    ".to_string());
            let mut r = row()
                .key(format!("fdiff-{}-{idx}", finding.id))
                .w_full()
                .px(8.0)
                .py(1.0)
                .gap(8.0)
                .items_start()
                .child(
                    text(num_str)
                        .font(mono_small(k))
                        .color(if line.highlighted {
                            c.text_base
                        } else {
                            c.text_faint
                        })
                        .w(32.0),
                )
                .child(text(sign).font(mono_small(k)).color(sign_color).w(10.0))
                .child(
                    text(line.text.clone())
                        .font(mono_small(k))
                        .color(c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                );
            if let Some(bg) = bg_opt {
                r = r.fill(bg);
            }
            if line.highlighted {
                r = r.border_sides([0.0, 0.0, 0.0, 2.0], accent_border);
            }
            rows = rows.child(r);
        }

        let mut box_el = col()
            .key(format!("review-finding-diff-{}", finding.id))
            .w_full()
            .radius(k.radius.sm)
            .fill(c.bg_base)
            .border(1.0, c.border_weak)
            .clip_rounded(k.radius.sm)
            .child(
                row()
                    .w_full()
                    .px(10.0)
                    .py(4.0)
                    .gap(8.0)
                    .center_y()
                    .justify_between()
                    .fill(c.layer_02)
                    .border_sides([0.0, 0.0, 1.0, 0.0], c.border_weak)
                    .child(
                        text(excerpt.header)
                            .font(mono_small(k))
                            .color(c.text_faint)
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(
                        Button::new("Open in Changes")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                                s.jump_to_finding_in_diff(&f_id_jump, tx);
                            })
                            .build(k)
                            .key(format!("diff-preview-jump-{}", finding.id)),
                    ),
            )
            .child(rows);

        if excerpt.truncated {
            box_el = box_el.child(
                row()
                    .w_full()
                    .px(10.0)
                    .py(4.0)
                    .border_sides([1.0, 0.0, 0.0, 0.0], c.border_weak)
                    .child(
                        text("… truncated · open in Changes for full diff")
                            .font(mono_small(k))
                            .color(c.text_faint),
                    ),
            );
        }
        return Some(box_el);
    }

    let snippet = finding
        .code_snippet
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(
        col()
            .key(format!("review-finding-snippet-{}", finding.id))
            .w_full()
            .padding(10.0)
            .radius(k.radius.sm)
            .fill(c.bg_base)
            .border(1.0, c.border_weak)
            .child(
                text(snippet.to_string())
                    .font(mono_small(k))
                    .color(c.text_base)
                    .wrap(),
            ),
    )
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

    if let Some(code_preview) = render_finding_code_preview(s, finding, border_col, k) {
        card = card.child(code_preview);
    }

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
    }

    if let Some(fix) = finding
        .fix_suggestion
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != finding.body.trim())
    {
        card = card.child(
            col()
                .w_full()
                .padding(10.0)
                .gap(4.0)
                .radius(k.radius.sm)
                .fill(c.layer_02)
                .border_sides([0.0, 0.0, 0.0, 2.0], c.success.fg)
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
