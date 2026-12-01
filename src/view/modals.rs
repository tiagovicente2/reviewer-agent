use rune::{col, row, text, El, TextEdit, Tx};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Dialog, Kit, Markdown, SegmentedControl, TextArea,
    TextInput,
};

use crate::model::{CustomInstruction, ReviewSubmitEvent};
use crate::policy::is_publishable_finding;
use crate::state::{ActiveModal, AppState, Screen};
use crate::storage::save_app_settings_async;
use crate::view::{mono_small, scroll_y};

pub fn build(s: &AppState, k: &Kit, layer: &mut Vec<El>) {
    let c = &k.c;

    // 1. Confirm Submit Review Modal
    if let ActiveModal::ConfirmSubmitReview { event } = s.modal {
        let pr_label = s
            .active_pr
            .as_ref()
            .map(|p| format!("{}#{}", p.repo, p.pull_request_number))
            .unwrap_or_else(|| "this pull request".to_string());

        let unpublished_count = s
            .active_review
            .as_ref()
            .map(|r| {
                r.findings
                    .iter()
                    .filter(|f| is_publishable_finding(f) && !f.is_published())
                    .count()
            })
            .unwrap_or(0);

        match event {
            ReviewSubmitEvent::Approve => {
                let body = col()
                    .w_full()
                    .min_w(0.0)
                    .px(16.0)
                    .pb(16.0)
                    .gap(12.0)
                    .child(
                        text(format!("Submit an approval for {pr_label} on GitHub."))
                            .font(k.ty.body)
                            .color(c.text_base)
                            .wrap(),
                    )
                    .child(
                        text("No review comment will be added.")
                            .font(k.ty.ui)
                            .color(c.text_muted)
                            .wrap(),
                    )
                    .child(
                        row()
                            .w_full()
                            .justify_end()
                            .flex_wrap()
                            .gap(8.0)
                            .child(
                                Button::new("Cancel")
                                    .variant(ButtonVariant::Ghost)
                                    .control_size(ControlSize::Regular)
                                    .on_press(|s: &mut AppState| s.modal = ActiveModal::None)
                                    .build(k)
                                    .key("modal-cancel-submit"),
                            )
                            .child(
                                Button::new("Approve PR")
                                    .variant(ButtonVariant::Submit)
                                    .control_size(ControlSize::Regular)
                                    .disabled(s.submitting_review)
                                    .on_press(|s: &mut AppState| {
                                        s.trigger_submit_review(ReviewSubmitEvent::Approve);
                                    })
                                    .build(k)
                                    .key("modal-confirm-submit"),
                            ),
                    );

                Dialog::new("confirm-submit-review", "Approve Pull Request?")
                    .open(true)
                    .fit()
                    .width(440.0)
                    .child(body)
                    .on_close(|s: &mut AppState| s.modal = ActiveModal::None)
                    .build(k, layer);
            }
            ReviewSubmitEvent::RequestChanges => {
                let desc = if unpublished_count > 0 {
                    format!(
                        "Submit Request Changes on {pr_label} with {unpublished_count} unpublished inline finding(s)."
                    )
                } else {
                    format!("Submit Request Changes on {pr_label}.")
                };

                let ai_draft = s
                    .active_review
                    .as_ref()
                    .map(|r| r.publishable_body.trim().to_string())
                    .filter(|d| !d.is_empty());
                let show_insert_draft =
                    s.review_body_edit.text.trim().is_empty() && ai_draft.is_some();

                let mut label_row = row()
                    .w_full()
                    .center_y()
                    .justify_between()
                    .gap(8.0)
                    .child(
                        text(if unpublished_count > 0 {
                            "Comment (optional)"
                        } else {
                            "Comment (required)"
                        })
                        .font(k.ty.small_medium)
                        .color(c.text_muted),
                    );
                if show_insert_draft && let Some(draft) = ai_draft {
                    label_row = label_row.child(
                        Button::new("Insert AI draft")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(move |s: &mut AppState| {
                                s.review_body_edit = TextEdit::new(draft.clone());
                            })
                            .build(k)
                            .key("modal-insert-ai-draft"),
                    );
                }

                let can_confirm = (unpublished_count > 0
                    || !s.review_body_edit.text.trim().is_empty())
                    && !s.submitting_review;

                let body = col()
                    .w_full()
                    .min_w(0.0)
                    .px(16.0)
                    .pb(16.0)
                    .gap(12.0)
                    .child(
                        text(desc)
                            .font(k.ty.body)
                            .color(c.text_base)
                            .wrap(),
                    )
                    .child(
                        col()
                            .w_full()
                            .gap(6.0)
                            .child(label_row)
                            .child(
                                TextArea::new(&s.review_body_edit)
                                    .label("Review comment")
                                    .placeholder(if unpublished_count > 0 {
                                        "Optional summary note for the author..."
                                    } else {
                                        "Explain the requested changes..."
                                    })
                                    .rows(4)
                                    .max_height(240.0)
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.review_body_edit)
                                    .build(k)
                                    .key("modal-submit-comment-input"),
                            ),
                    )
                    .child(
                        row()
                            .w_full()
                            .justify_end()
                            .flex_wrap()
                            .gap(8.0)
                            .child(
                                Button::new("Cancel")
                                    .variant(ButtonVariant::Ghost)
                                    .control_size(ControlSize::Regular)
                                    .on_press(|s: &mut AppState| s.modal = ActiveModal::None)
                                    .build(k)
                                    .key("modal-cancel-submit"),
                            )
                            .child(
                                Button::new("Request Changes")
                                    .variant(ButtonVariant::Submit)
                                    .control_size(ControlSize::Regular)
                                    .disabled(!can_confirm)
                                    .on_press(|s: &mut AppState| {
                                        s.trigger_submit_review(ReviewSubmitEvent::RequestChanges);
                                    })
                                    .build(k)
                                    .key("modal-confirm-submit"),
                            ),
                    );

                Dialog::new("confirm-submit-review", "Request Changes")
                    .open(true)
                    .fit()
                    .width(640.0)
                    .child(body)
                    .on_close(|s: &mut AppState| s.modal = ActiveModal::None)
                    .build(k, layer);
            }
        }
    }

    // 2. Confirm Clear Cache Modal
    if matches!(s.modal, ActiveModal::ConfirmClearCache) {
        let body = col()
            .w_full()
            .min_w(0.0)
            .px(16.0)
            .pb(16.0)
            .gap(12.0)
            .child(
                text("Cached pull requests and generated reviews will be removed.")
                    .font(k.ty.body)
                    .color(c.text_base)
                    .wrap(),
            )
            .child(
                text(format!(
                    "This will delete {} cached PR details, {} diffs, {} saved AI reviews, and {} cached repositories / {} worktrees from disk.",
                    s.cache_stats.pull_request_details,
                    s.cache_stats.pull_request_diffs,
                    s.cache_stats.generated_reviews,
                    s.cache_stats.cached_repos,
                    s.cache_stats.cached_worktrees
                ))
                .font(k.ty.ui)
                .color(c.text_muted)
                .wrap(),
            )
            .child(
                row()
                    .w_full()
                    .justify_end()
                    .flex_wrap()
                    .gap(8.0)
                    .child(
                        Button::new("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut AppState| s.modal = ActiveModal::None)
                            .build(k)
                            .key("modal-cancel-clear"),
                    )
                    .child(
                        Button::new("Clear All Cached Data")
                            .variant(ButtonVariant::Submit)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut AppState| s.trigger_clear_cache())
                            .build(k)
                            .key("modal-confirm-clear"),
                    ),
            );

        Dialog::new("confirm-clear-cache", "Clear Local Cache?")
            .open(true)
            .fit()
            .width(460.0)
            .child(body)
            .on_close(|s: &mut AppState| s.modal = ActiveModal::None)
            .build(k, layer);
    }

    // 3. Instruction Editor Modal
    if let ActiveModal::InstructionEditor { index } = s.modal {
        let title = if index.is_some() {
            "Edit Reviewer Instruction"
        } else {
            "New Reviewer Instruction"
        };

        let body = col()
            .w_full()
            .min_w(0.0)
            .px(16.0)
            .pb(16.0)
            .gap(12.0)
            .child(
                text("Appended to the system prompt for every AI review.")
                    .font(k.ty.ui)
                    .color(c.text_muted)
                    .wrap(),
            )
            .child(
                col()
                    .w_full()
                    .gap(4.0)
                    .child(text("Title").font(k.ty.small_medium).color(c.text_muted))
                    .child(
                        TextInput::new(&s.instruction_name_edit)
                            .placeholder("Instruction name (e.g. Security Checklist)")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.instruction_name_edit)
                            .build(k)
                            .key("modal-inst-name"),
                    ),
            )
            .child(
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        row()
                            .w_full()
                            .center_y()
                            .justify_between()
                            .gap(8.0)
                            .child(
                                text("Markdown Instructions")
                                    .font(k.ty.small_medium)
                                    .color(c.text_muted),
                            )
                            .child(
                                SegmentedControl::new(
                                    &["Source", "Read"],
                                    Some(if s.instruction_editor_read_mode { 1 } else { 0 }),
                                )
                                .label("Instruction view mode")
                                .fit()
                                .on_pick(|s: &mut AppState, idx, _| {
                                    s.instruction_editor_read_mode = idx == 1;
                                })
                                .build(k)
                                .key("modal-inst-view-mode"),
                            ),
                    )
                    .child(if s.instruction_editor_read_mode {
                        let preview_inner = if s.instruction_body_edit.text.trim().is_empty() {
                            col().w_full().padding(14.0).child(
                                text("Nothing to preview yet. Switch to Source to write Markdown instructions.")
                                    .font(k.ty.ui)
                                    .color(c.text_muted),
                            )
                        } else {
                            col().w_full().padding(14.0).child(
                                Markdown::new(&s.instruction_body_edit.text)
                                    .selectable(true)
                                    .scroll_wide(true)
                                    .build(k)
                                    .key("modal-inst-read-md"),
                            )
                        };
                        scroll_y(preview_inner)
                            .key("modal-inst-read-scroll")
                            .w_full()
                            .min_h(260.0)
                            .max_h(440.0)
                            .radius(k.radius.sm)
                            .fill(c.bg_base)
                            .border(1.0, c.border_weak)
                    } else {
                        TextArea::new(&s.instruction_body_edit)
                            .placeholder("Write custom rules for the AI reviewer...")
                            .rows(14)
                            .max_height(440.0)
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.instruction_body_edit)
                            .build(k)
                            .key("modal-inst-body")
                    }),
            )
            .child(
                row()
                    .w_full()
                    .justify_end()
                    .gap(8.0)
                    .child(
                        Button::new("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut AppState| s.modal = ActiveModal::None)
                            .build(k)
                            .key("modal-inst-cancel"),
                    )
                    .child(
                        Button::new("Save Instruction")
                            .variant(ButtonVariant::Submit)
                            .control_size(ControlSize::Regular)
                            .on_press(move |s: &mut AppState| {
                                let name = s.instruction_name_edit.text.trim().to_string();
                                let content = s.instruction_body_edit.text.clone();
                                if let Some(idx) = index
                                    && let Some(existing) =
                                        s.settings.custom_instructions.get_mut(idx)
                                {
                                    if !name.is_empty() {
                                        existing.name = name;
                                    }
                                    existing.content = content;
                                } else {
                                    let next_num = s.settings.custom_instructions.len() + 1;
                                    let mut id_num = next_num;
                                    while s
                                        .settings
                                        .custom_instructions
                                        .iter()
                                        .any(|i| i.id == format!("instruction-{id_num}"))
                                    {
                                        id_num += 1;
                                    }
                                    let new_id = format!("instruction-{id_num}");
                                    s.settings.custom_instructions.push(CustomInstruction {
                                        id: new_id.clone(),
                                        name: if name.is_empty() {
                                            format!("Instruction {id_num}")
                                        } else {
                                            name
                                        },
                                        content,
                                    });
                                    s.selected_instruction_id = Some(new_id);
                                }
                                s.sync_selected_instruction();
                                save_app_settings_async(s.settings.clone());
                                s.sync_remote_preferences();
                                s.modal = ActiveModal::None;
                            })
                            .build(k)
                            .key("modal-inst-save"),
                    ),
            );

        Dialog::new("instruction-editor", title)
            .open(true)
            .fit()
            .width(920.0)
            .child(body)
            .on_close(|s: &mut AppState| s.modal = ActiveModal::None)
            .build(k, layer);
    }

    // 4. Error Log Modal
    if matches!(s.modal, ActiveModal::ErrorLog) {
        let mut list = col().w_full().gap(8.0);
        if s.error_log.is_empty() {
            list = list.child(
                text("No errors recorded in this session.")
                    .font(k.ty.ui)
                    .color(c.text_muted)
                    .wrap(),
            );
        } else {
            for entry in &s.error_log {
                list = list.child(
                    col()
                        .key(format!("err-entry-{}", entry.id))
                        .w_full()
                        .padding(10.0)
                        .gap(4.0)
                        .radius(k.radius.sm)
                        .fill(c.layer_02)
                        .border(1.0, c.danger.border)
                        .child(
                            row()
                                .w_full()
                                .center_y()
                                .justify_between()
                                .gap(8.0)
                                .child(
                                    text(entry.context.clone())
                                        .font(k.ty.ui_medium)
                                        .color(c.danger.fg)
                                        .grow(1.0)
                                        .min_w(0.0)
                                        .wrap(),
                                )
                                .child(
                                    text(entry.timestamp.clone())
                                        .font(mono_small(k))
                                        .color(c.text_faint),
                                ),
                        )
                        .child(
                            text(entry.message.clone())
                                .font(mono_small(k))
                                .color(c.text_base)
                                .wrap(),
                        ),
                );
            }
        }

        let body = col()
            .w_full()
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .px(16.0)
            .pb(16.0)
            .gap(10.0)
            .child(
                text("Diagnostic details from GitHub CLI and coding agent commands.")
                    .font(k.ty.ui)
                    .color(c.text_muted)
                    .wrap(),
            )
            .child(scroll_y(list).grow(1.0).min_h(0.0))
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .child(
                        Button::new("Clear Log")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut AppState| s.error_log.clear())
                            .build(k),
                    )
                    .child(
                        Button::new("Close")
                            .variant(ButtonVariant::Neutral)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut AppState| s.modal = ActiveModal::None)
                            .build(k),
                    ),
            );

        Dialog::new("error-log", "Session Error Log")
            .open(true)
            .width(760.0)
            .child(body)
            .on_close(|s: &mut AppState| s.modal = ActiveModal::None)
            .build(k, layer);
    }

    // 5. Confirm Discard Settings Modal
    if matches!(s.modal, ActiveModal::ConfirmDiscardSettings) {
        let body = col()
            .w_full()
            .min_w(0.0)
            .px(16.0)
            .pb(16.0)
            .gap(14.0)
            .child(
                text("Your Markdown export folder edit has not been saved yet. Save it before returning to the workspace?")
                    .font(k.ty.body)
                    .color(c.text_base)
                    .wrap(),
            )
            .child(
                row()
                    .w_full()
                    .justify_end()
                    .flex_wrap()
                    .gap(8.0)
                    .child(
                        Button::new("Stay")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut AppState| s.modal = ActiveModal::None)
                            .build(k)
                            .key("modal-discard-stay"),
                    )
                    .child(
                        Button::new("Discard Changes")
                            .variant(ButtonVariant::Neutral)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut AppState| {
                                s.discard_settings_edits();
                                s.modal = ActiveModal::None;
                                s.screen = Screen::Workspace;
                            })
                            .build(k)
                            .key("modal-discard-confirm"),
                    )
                    .child(
                        Button::new("Save & Leave")
                            .variant(ButtonVariant::Submit)
                            .control_size(ControlSize::Regular)
                            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                                s.persist_settings(tx);
                                s.modal = ActiveModal::None;
                                s.screen = Screen::Workspace;
                            })
                            .build(k)
                            .key("modal-save-leave"),
                    ),
            );

        Dialog::new("confirm-discard-settings", "Unsaved Settings Changes")
            .open(true)
            .fit()
            .width(480.0)
            .child(body)
            .on_close(|s: &mut AppState| s.modal = ActiveModal::None)
            .build(k, layer);
    }
}
