use rune::{col, icon, row, text, El, Tx};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Kit, Markdown,
};
use rune_theme_opencode::icons;

use crate::model::ReviewSeverity;
use crate::state::{AppState, WorkspaceTab};
use crate::view::settings::tone_pill;
use crate::view::{mono_small, scroll_y, severity_pill, skeleton_bar, verdict_pill};

pub fn loading_view(k: &Kit) -> El {
    let c = &k.c;
    let desc_card = col()
        .key("overview-loading-desc")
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
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(icon(&icons::FILE_DOCUMENT, 14.0).color(c.icon_muted))
                        .child(
                            text("Pull Request Description")
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        ),
                )
                .child(
                    text("Loading metadata from GitHub...")
                        .font(k.ty.small)
                        .color(c.text_muted),
                ),
        )
        .child(skeleton_bar(k, Some(180.0), 16.0))
        .child(skeleton_bar(k, None, 12.0))
        .child(skeleton_bar(k, Some(520.0), 12.0))
        .child(skeleton_bar(k, Some(410.0), 12.0))
        .child(skeleton_bar(k, Some(300.0), 12.0));

    let files_card = col()
        .key("overview-loading-files")
        .w_full()
        .padding(16.0)
        .gap(10.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_weak)
        .child(
            text("Changed Files")
                .font(k.ty.ui_medium)
                .color(c.text_base),
        )
        .child(skeleton_bar(k, None, 32.0))
        .child(skeleton_bar(k, None, 32.0))
        .child(skeleton_bar(k, None, 32.0));

    scroll_y(
        col().w_full().items_center().child(
            col()
                .w_full()
                .max_w(920.0)
                .padding(20.0)
                .gap(16.0)
                .child(desc_card)
                .child(files_card),
        ),
    )
    .key("overview-loading-scroll")
    .w_full()
    .h_full()
    .min_h(0.0)
}

pub fn view(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let Some(pr) = &s.active_pr else {
        return col();
    };

    let mut content = col()
        .key("overview-content")
        .w_full()
        .max_w(920.0)
        .padding(20.0)
        .gap(16.0);

    // 1. AI Summary Card (canonical home for the AI summary)
    if let Some(review) = &s.active_review {
        let findings_len = review.findings.len();
        let published_len = review.findings.iter().filter(|f| f.is_published()).count();
        let mut meta_parts: Vec<String> = Vec::new();
        if !review.model_label.trim().is_empty() {
            meta_parts.push(review.model_label.trim().to_string());
        }
        if !review.reviewed_head_sha.is_empty() {
            let short_sha =
                &review.reviewed_head_sha[..review.reviewed_head_sha.len().min(7)];
            meta_parts.push(short_sha.to_string());
        }
        let meta_text = meta_parts.join(" · ");

        let mut header_left = row()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(icon(&icons::BRAIN, 16.0).color(c.text_accent))
            .child(
                text("AI Summary")
                    .font(k.ty.ui_medium)
                    .color(c.text_base),
            )
            .child(verdict_pill(k, review.verdict_recommendation));
        if s.is_active_review_pre_review() {
            header_left = header_left
                .child(tone_pill(k, "Pre-review", &c.info).key("overview-prereview-badge"));
        }
        if review.severity != ReviewSeverity::Info {
            header_left = header_left.child(severity_pill(k, review.severity));
        }
        if !meta_text.is_empty() {
            header_left = header_left.child(
                text(meta_text)
                    .font(k.ty.small)
                    .color(c.text_muted),
            );
        }

        let review_btn_label = if findings_len > 0 {
            format!("Findings ({findings_len})")
        } else {
            "AI Review".to_string()
        };

        let mut review_card = col()
            .key("overview-ai-card")
            .w_full()
            .padding(16.0)
            .gap(10.0)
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
                    .child(header_left)
                    .child(
                        row()
                            .gap(6.0)
                            .center_y()
                            .child(
                                Button::new(review_btn_label)
                                    .variant(ButtonVariant::Ghost)
                                    .control_size(ControlSize::Small)
                                    .on_press(|s: &mut AppState| {
                                        s.active_tab = WorkspaceTab::Review;
                                    })
                                    .build(k)
                                    .key("overview-goto-review"),
                            )
                            .child(
                                Button::new("Inspect Diff")
                                    .variant(ButtonVariant::Neutral)
                                    .control_size(ControlSize::Small)
                                    .on_press(|s: &mut AppState| {
                                        s.active_tab = WorkspaceTab::Changes;
                                    })
                                    .build(k)
                                    .key("overview-goto-diff"),
                            ),
                    ),
            )
            .child(
                Markdown::new(&review.summary)
                    .selectable(true)
                    .scroll_wide(true)
                    .build(k)
                    .key("overview-ai-summary-md"),
            );

        if findings_len > 0 {
            review_card = review_card.child(
                text(format!(
                    "{findings_len} finding(s) · {published_len} published to GitHub"
                ))
                .font(k.ty.small)
                .color(c.text_muted),
            );
        }

        if review.diff_was_truncated {
            review_card = review_card.child(
                row()
                    .w_full()
                    .px(10.0)
                    .py(8.0)
                    .gap(8.0)
                    .radius(k.radius.sm)
                    .fill(c.warning.bg)
                    .border(1.0, c.warning.border)
                    .center_y()
                    .child(icon(&icons::WARNING, 14.0).color(c.warning.fg))
                    .child(
                        text("Large diff was truncated to fit the AI agent context limit. Some changed files may not have been analyzed.")
                            .font(k.ty.small)
                            .color(c.text_base)
                            .grow(1.0)
                            .min_w(0.0)
                            .wrap(),
                    ),
            );
        }

        content = content.child(review_card);
    }

    // 2. Pull Request Description (Markdown)
    let body_md = if pr.body.trim().is_empty() {
        "_No description provided by the author._"
    } else {
        pr.body.as_str()
    };

    let description_card = col()
        .key("overview-description-card")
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
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(icon(&icons::FILE_DOCUMENT, 14.0).color(c.icon_muted))
                        .child(
                            text("Pull Request Description")
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        ),
                )
                .child(
                    text(format!("HEAD {}", pr.short_head_sha()))
                        .font(mono_small(k))
                        .color(c.text_faint),
                ),
        )
        .child({
            let mut md = Markdown::new(body_md).selectable(true).scroll_wide(true);
            let has_images = !s.loaded_images.is_empty()
                && (body_md.contains("![") || body_md.contains("<img"));
            if has_images {
                let imgs = s.loaded_images.clone();
                md = md.images(move |src| imgs.get(src).cloned());
            }
            md.build(k).key(format!("overview-md-{}", pr.pr_key()))
        });

    content = content.child(description_card);

    // 3. Changed Files Summary Card
    let mut files_list = col().w_full().gap(4.0);
    for (idx, f) in pr.files.iter().enumerate() {
        let path = f.path.clone();
        let path_click = path.clone();
        let finding_count = s.pr_file_finding_counts.get(idx).copied().unwrap_or(0);

        let file_row = row()
            .key(format!("overview-file-{idx}"))
            .role("button")
            .label(path.clone())
            .w_full()
            .px(10.0)
            .py(8.0)
            .radius(k.radius.sm)
            .fill(c.layer_02)
            .hover(c.hover)
            .center_y()
            .justify_between()
            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                s.jump_to_file_in_diff(&path_click, tx);
            })
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .child(icon(&icons::CODE, 14.0).color(c.icon_muted))
                    .child(
                        text(path)
                            .font(mono_small(k))
                            .color(c.text_base)
                            .truncate(),
                    ),
            )
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .children(if finding_count > 0 {
                        Some(
                            Badge::new(format!("{finding_count} finding(s)"))
                                .variant(BadgeVariant::Accent)
                                .build(k),
                        )
                    } else {
                        None
                    })
                    .child(
                        text(format!("+{}", f.additions))
                            .font(mono_small(k))
                            .color(c.success.fg),
                    )
                    .child(
                        text(format!("\u{2212}{}", f.deletions))
                            .font(mono_small(k))
                            .color(c.danger.fg),
                    ),
            );
        files_list = files_list.child(file_row);
    }

    let files_card = col()
        .key("overview-files-card")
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
                .child(
                    text(format!("Changed Files ({})", pr.files.len()))
                        .font(k.ty.ui_medium)
                        .color(c.text_base),
                )
                .child(
                    text("Click a file to inspect its diff")
                        .font(k.ty.small)
                        .color(c.text_faint),
                ),
        )
        .child(files_list);

    content = content.child(files_card);

    scroll_y(
        col()
            .w_full()
            .items_center()
            .child(content),
    )
    .key(format!("overview-scroll-{}", pr.pr_key()))
    .w_full()
    .h_full()
    .min_h(0.0)
}
