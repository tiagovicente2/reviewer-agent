use rune::{col, row, text, El};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Dialog, Kit, TextArea, TextInput,
};

use crate::model::{CustomInstruction, ReviewSubmitEvent};
use crate::policy::is_publishable_finding;
use crate::state::{ActiveModal, AppState};
use crate::storage::save_app_settings;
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

        let desc = match event {
            ReviewSubmitEvent::Approve => format!(
                "You are about to submit an APPROVE review on {pr_label}."
            ),
            ReviewSubmitEvent::RequestChanges => format!(
                "You are about to submit a REQUEST_CHANGES review on {pr_label} with {unpublished_count} unpublished inline finding(s)."
            ),
        };

        let body = col()
            .w_full()
            .padding(16.0)
            .gap(16.0)
            .child(
                text("Explicit confirmation is required before publishing a formal GitHub review decision.")
                    .font(k.ty.ui)
                    .color(c.text_muted)
                    .wrap(),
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
                            .key("modal-cancel-submit"),
                    )
                    .child(
                        Button::new(format!("Confirm {}", event.label()))
                            .variant(ButtonVariant::Submit)
                            .control_size(ControlSize::Regular)
                            .on_press(move |s: &mut AppState| {
                                s.trigger_submit_review(event);
                            })
                            .build(k)
                            .key("modal-confirm-submit"),
                    ),
            );

        Dialog::new("confirm-submit-review", format!("Submit {}?", event.label()))
            .open(true)
            .fit()
            .width(440.0)
            .description(desc)
            .child(body)
            .on_close(|s: &mut AppState| s.modal = ActiveModal::None)
            .build(k, layer);
    }

    // 2. Confirm Clear Cache Modal
    if matches!(s.modal, ActiveModal::ConfirmClearCache) {
        let body = col()
            .w_full()
            .padding(16.0)
            .gap(16.0)
            .child(
                text(format!(
                    "This will delete {} cached PR details, {} diffs, and {} saved AI reviews from disk.",
                    s.cache_stats.pull_request_details,
                    s.cache_stats.pull_request_diffs,
                    s.cache_stats.generated_reviews
                ))
                .font(k.ty.ui)
                .color(c.text_muted)
                .wrap(),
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
            .width(420.0)
            .description("Cached pull requests and generated reviews will be removed.")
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
            .padding(16.0)
            .gap(12.0)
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
                    .gap(4.0)
                    .child(
                        text("Markdown Instructions")
                            .font(k.ty.small_medium)
                            .color(c.text_muted),
                    )
                    .child(
                        TextArea::new(&s.instruction_body_edit)
                            .placeholder("Write custom rules for the AI reviewer...")
                            .rows(6)
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.instruction_body_edit)
                            .build(k)
                            .key("modal-inst-body"),
                    ),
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
                                if let Some(idx) = index {
                                    if let Some(existing) =
                                        s.settings.custom_instructions.get_mut(idx)
                                    {
                                        if !name.is_empty() {
                                            existing.name = name;
                                        }
                                        existing.content = content;
                                    }
                                } else {
                                    let next_num = s.settings.custom_instructions.len() + 1;
                                    s.settings.custom_instructions.push(CustomInstruction {
                                        id: format!("instruction-{next_num}"),
                                        name: if name.is_empty() {
                                            format!("Instruction {next_num}")
                                        } else {
                                            name
                                        },
                                        content,
                                    });
                                }
                                let _ = save_app_settings(&s.settings);
                                s.modal = ActiveModal::None;
                            })
                            .build(k)
                            .key("modal-inst-save"),
                    ),
            );

        Dialog::new("instruction-editor", title)
            .open(true)
            .fit()
            .width(520.0)
            .description("Appended to the system prompt for every AI review.")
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
                    .color(c.text_muted),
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
                                .child(
                                    text(entry.context.clone())
                                        .font(k.ty.ui_medium)
                                        .color(c.danger.fg),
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
            .min_h(0.0)
            .padding(16.0)
            .gap(12.0)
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
            .width(560.0)
            .description("Diagnostic details from GitHub CLI and coding agent commands.")
            .child(body)
            .on_close(|s: &mut AppState| s.modal = ActiveModal::None)
            .build(k, layer);
    }
}
