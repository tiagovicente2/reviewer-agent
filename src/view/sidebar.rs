use rune::{col, icon, oklch, row, text, Color, El, TextEdit, Tx};
use rune_kit::shell::{RowStatus, Sidebar, SidebarRow};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    SegmentedControl, TextInput,
};
use rune_theme_opencode::icons;

use crate::model::{InboxFilter, ReviewRequestType, SearchMode};
use crate::state::{ActiveModal, AppState, Screen};
use crate::view::skeleton_bar;

pub fn view(s: &AppState, k: &Kit) -> El {
    let c = &k.c;

    // 1. Search field + Search mode pills
    let search_input = TextInput::new(&s.search_edit)
        .placeholder("URL / owner/repo#123 / owner/repo 123")
        .leading_icon(k.glyph.search)
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.search_edit)
        .on_submit(|s: &mut AppState, _| s.run_search())
        .on_action(|s: &mut AppState, _| {
            s.search_edit = TextEdit::new("");
            s.search_results = None;
        })
        .build(k)
        .key("sidebar-search");

    let mut mode_pills = row().w_full().gap(4.0).flex_wrap().center_y();
    for mode in SearchMode::ALL {
        let active = s.search_mode == mode;
        let pill = row()
            .key(format!("search-mode-{:?}", mode))
            .role("button")
            .label(mode.label())
            .h(20.0)
            .px(6.0)
            .radius(4.0)
            .center()
            .fill(if active { c.layer_03 } else { Color::TRANSPARENT })
            .border(
                0.5,
                if active {
                    c.border_strong
                } else {
                    Color::TRANSPARENT
                },
            )
            .hover(c.hover)
            .on_press(move |s: &mut AppState| {
                s.search_mode = mode;
                if !s.search_edit.text.trim().is_empty() {
                    s.run_search();
                }
            })
            .child(
                text(mode.label())
                    .font(k.ty.small_medium)
                    .color(if active { c.text_base } else { c.text_faint }),
            );
        mode_pills = mode_pills.child(pill);
    }

    // 2. Inbox filter segmented control (All / Direct / Team) — single-pass count & filter
    let source_prs = s.search_results.as_deref().unwrap_or(&s.inbox_prs);
    let mut direct_count = 0usize;
    let mut team_count = 0usize;
    let mut prs = Vec::with_capacity(source_prs.len());
    for pr in source_prs {
        match pr.review_request_type {
            ReviewRequestType::Direct => {
                direct_count += 1;
                if matches!(s.inbox_filter, InboxFilter::All | InboxFilter::Direct) {
                    prs.push(pr);
                }
            }
            ReviewRequestType::Team => {
                team_count += 1;
                if matches!(s.inbox_filter, InboxFilter::All | InboxFilter::Team) {
                    prs.push(pr);
                }
            }
        }
    }

    let seg_labels = [
        format!("All ({})", source_prs.len()),
        format!("Direct ({direct_count})"),
        format!("Team ({team_count})"),
    ];
    let selected_seg = match s.inbox_filter {
        InboxFilter::All => Some(0),
        InboxFilter::Direct => Some(1),
        InboxFilter::Team => Some(2),
    };

    let filter_seg = SegmentedControl::new(&seg_labels, selected_seg)
        .label("Filter pull requests")
        .width(None)
        .on_pick(|s: &mut AppState, idx, _| {
            s.inbox_filter = match idx {
                1 => InboxFilter::Direct,
                2 => InboxFilter::Team,
                _ => InboxFilter::All,
            };
        })
        .build(k)
        .key("inbox-filter");

    // 3. Header title row with Refresh & Clear Search
    let is_searching = s.search_results.is_some();
    let header_title = if is_searching {
        "Search Results"
    } else {
        "Review Inbox"
    };

    let mut header_bar = row()
        .w_full()
        .center_y()
        .justify_between()
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    text(header_title)
                        .font(k.ty.ui_medium)
                        .color(c.text_base),
                )
                .child(
                    Badge::new(format!("{}", prs.len()))
                        .variant(BadgeVariant::Subtle)
                        .build(k),
                ),
        );

    let mut header_actions = row().gap(4.0).center_y();
    if is_searching {
        header_actions = header_actions.child(
            Button::new("Reset")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    s.search_results = None;
                    s.search_edit = TextEdit::new("");
                })
                .build(k)
                .key("clear-search"),
        );
    }
    header_actions = header_actions.child(
        IconButton::new(&icons::REFRESH)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .help("Refresh inbox (⌘R)")
            .on_press(|s: &mut AppState| s.refresh_inbox())
            .build(k)
            .key("refresh-inbox"),
    );
    header_bar = header_bar.child(header_actions);

    let header_block = col()
        .key("sidebar-controls")
        .w_full()
        .gap(8.0)
        .pb(6.0)
        .child(header_bar)
        .child(search_input)
        .child(mode_pills)
        .child(filter_seg);

    // 4. Footer status bar (Auth status + Agent + Settings + Error log)
    let auth_label = if s.auth_loading {
        "Checking GitHub...".to_string()
    } else if s.auth.authenticated {
        format!(
            "@{}",
            s.auth.username.as_deref().unwrap_or("authenticated")
        )
    } else {
        "GitHub Sign In".to_string()
    };

    let footer_bar = col()
        .key("sidebar-footer")
        .w_full()
        .gap(6.0)
        .pt(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], c.border_weak)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(
                            icon(
                                if s.auth_loading {
                                    &icons::REFRESH
                                } else if s.auth.authenticated {
                                    &icons::CIRCLE_CHECK
                                } else {
                                    &icons::WARNING
                                },
                                13.0,
                            )
                            .color(if s.auth_loading {
                                c.text_muted
                            } else if s.auth.authenticated {
                                c.success.fg
                            } else {
                                c.warning.fg
                            }),
                        )
                        .child(
                            text(auth_label)
                                .font(k.ty.small_medium)
                                .color(c.text_muted)
                                .truncate(),
                        ),
                )
                .child(
                    Badge::new(s.settings.code_agent.label())
                        .variant(BadgeVariant::Neutral)
                        .build(k),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(4.0)
                .center_y()
                .justify_between()
                .child(
                    SidebarRow::new("Settings")
                        .icon(&icons::SLIDERS)
                        .detail("⌘,")
                        .height(30.0)
                        .on_select(|s: &mut AppState, _| s.screen = Screen::Settings)
                        .build(k)
                        .key("open-settings"),
                )
                .children(if !s.error_log.is_empty() {
                    Some(
                        Button::new(format!("{} Errors", s.error_log.len()))
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut AppState| s.modal = ActiveModal::ErrorLog)
                            .build(k)
                            .key("open-error-log"),
                    )
                } else {
                    None
                }),
        );

    let mut sb = Sidebar::new()
        .label("Pull Request Inbox")
        .inset(0.0)
        .header_gap(6.0)
        .header_padding(0.0, 8.0)
        .row_gap(4.0)
        .header(header_block)
        .footer(footer_bar);

    if prs.is_empty() {
        if s.inbox_loading || s.search_loading {
            let mut skeleton = col()
                .key("inbox-loading-skeleton")
                .w_full()
                .gap(6.0)
                .child(
                    row()
                        .px(4.0)
                        .gap(6.0)
                        .center_y()
                        .child(icon(&icons::REFRESH, 12.0).color(c.text_muted))
                        .child(
                            text(if s.search_loading {
                                "Searching GitHub..."
                            } else {
                                "Loading pull requests from GitHub..."
                            })
                            .font(k.ty.small)
                            .color(c.text_muted),
                        ),
                );
            for i in 0..5 {
                skeleton = skeleton.child(
                    col()
                        .key(format!("inbox-skel-{i}"))
                        .w_full()
                        .padding(10.0)
                        .gap(6.0)
                        .radius(k.radius.md)
                        .fill(c.layer_01)
                        .border(0.5, c.border_weak)
                        .child(skeleton_bar(k, None, 11.0))
                        .child(skeleton_bar(k, Some(150.0), 9.0)),
                );
            }
            sb = sb.child(skeleton);
        } else if s.search_results.is_none() && let Some(err) = &s.inbox_error {
            let err_box = col()
                .key("inbox-error")
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .radius(k.radius.md)
                .fill(c.danger.bg)
                .border(1.0, c.danger.border)
                .child(
                    text("Failed to load PR inbox")
                        .font(k.ty.small_medium)
                        .color(c.danger.fg),
                )
                .child(text(err.clone()).font(k.ty.small).color(c.text_base).wrap())
                .child(
                    Button::new("Retry")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .icon(&icons::REFRESH)
                        .on_press(|s: &mut AppState| s.refresh_inbox())
                        .build(k)
                        .key("inbox-retry-btn"),
                );
            sb = sb.child(err_box);
        } else {
            let empty_msg = if !s.auth.authenticated {
                "Sign in with GitHub CLI (`gh auth login`) to load review requests."
            } else {
                "No pull requests match the current filter."
            };
            let empty_box = col()
                .key("inbox-empty")
                .w_full()
                .padding(16.0)
                .gap(8.0)
                .radius(k.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_weak)
                .child(text(empty_msg).font(k.ty.small).color(c.text_muted).wrap());
            sb = sb.child(empty_box);
        }
    } else {
        if s.search_loading {
            sb = sb.child(
                row()
                    .key("inbox-searching-pill")
                    .w_full()
                    .px(10.0)
                    .py(6.0)
                    .gap(6.0)
                    .radius(k.radius.sm)
                    .fill(c.info.bg)
                    .border(0.5, c.info.border)
                    .center_y()
                    .child(icon(&icons::REFRESH, 12.0).color(c.info.fg))
                    .child(text("Searching GitHub...").font(k.ty.small).color(c.info.fg)),
            );
        }
        for pr in prs {
            let pr_key = pr.key();
            let repo = pr.repo.clone();
            let number = pr.number;
            let selected = s.selected_pr_key.as_deref() == Some(pr_key.as_str());
            let generating = s.review_generating_key.as_deref() == Some(pr_key.as_str());

            let subtitle = format!(
                "{}#{} · @{}{}",
                pr.repo,
                pr.number,
                pr.author,
                if pr.is_draft {
                    " · Draft"
                } else if pr.review_request_type == ReviewRequestType::Team {
                    " · Team"
                } else {
                    ""
                }
            );

            let mut r = SidebarRow::new(pr.title.clone())
                .height(48.0)
                .avatar(repo_avatar(&pr.repo, k))
                .subtitle(subtitle)
                .selected(selected)
                .on_select(move |s: &mut AppState, _: &mut Tx| {
                    s.select_pull_request(&repo, number, false);
                });

            if generating {
                r = r.status(RowStatus::Busy);
            } else if pr.review_request_type == ReviewRequestType::Direct && !pr.is_draft {
                r = r.status(RowStatus::Unread);
            }

            sb = sb.child(r.build(k).key(format!("pr-row-{pr_key}")));
        }
    }

    sb.build(k)
}

fn repo_avatar(repo: &str, k: &Kit) -> El {
    let short = repo
        .split('/')
        .nth(1)
        .unwrap_or(repo)
        .chars()
        .next()
        .unwrap_or('R')
        .to_ascii_uppercase()
        .to_string();
    let hash = repo.bytes().fold(0u32, |acc, b| acc.wrapping_mul(31) + b as u32);
    let hue = (hash % 360) as f32;
    row()
        .size(18.0, 18.0)
        .radius(4.0)
        .center()
        .fill(oklch(0.58, 0.12, hue))
        .child(text(short).font(k.ty.small_medium).color(Color::WHITE))
}
