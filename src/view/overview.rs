use rune::{col, icon, row, text, El, Tx};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Kit, Markdown,
};
use rune_theme_opencode::icons;

use crate::state::{AppState, WorkspaceTab, paths_match};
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

    // 1. AI Review Summary Banner (if available)
    if let Some(review) = &s.active_review {
        let findings_len = review.findings.len();
        let published_len = review.findings.iter().filter(|f| f.is_published()).count();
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
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(icon(&icons::BRAIN, 16.0).color(c.text_accent))
                            .child(
                                text("AI Review Summary")
                                    .font(k.ty.ui_medium)
                                    .color(c.text_base),
                            )
                            .child(verdict_pill(k, review.verdict_recommendation))
                            .child(severity_pill(k, review.severity))
                            .child(
                                Badge::new(review.model_label.clone())
                                    .variant(BadgeVariant::Subtle)
                                    .build(k),
                            ),
                    )
                    .child(
                        row()
                            .gap(6.0)
                            .center_y()
                            .child(
                                Button::new(format!("View Findings ({findings_len})"))
                                    .variant(ButtonVariant::Ghost)
                                    .control_size(ControlSize::Small)
                                    .on_press(|s: &mut AppState| {
                                        s.active_tab = WorkspaceTab::Review;
                                    })
                                    .build(k)
                                    .key("overview-goto-review"),
                            )
                            .child(
                                Button::new("Inspect in Diff")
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
                text(review.summary.clone())
                    .font(k.ty.body)
                    .color(c.text_base)
                    .wrap(),
            )
            .child(
                text(format!(
                    "{findings_len} total findings · {published_len} published to GitHub · Reviewed commit {}",
                    &review.reviewed_head_sha[..review.reviewed_head_sha.len().min(7)]
                ))
                .font(k.ty.small)
                .color(c.text_muted),
            );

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
            let imgs = s.loaded_images.clone();
            Markdown::new(body_md)
                .selectable(true)
                .scroll_wide(true)
                .images(move |src| imgs.get(src).cloned())
                .build(k)
                .key(format!("overview-md-{}", pr.pr_key()))
        });

    content = content.child(description_card);

    // 3. Changed Files Summary Card
    let mut files_list = col().w_full().gap(4.0);
    for (idx, f) in pr.files.iter().enumerate() {
        let path = f.path.clone();
        let finding_count = s
            .active_review
            .as_ref()
            .map(|r| {
                r.findings
                    .iter()
                    .filter(|finding| paths_match(&finding.file_path, &path))
                    .count()
            })
            .unwrap_or(0);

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
                s.active_tab = WorkspaceTab::Changes;
                s.diff.scroll_to_file(idx, tx);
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
