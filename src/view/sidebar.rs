use rune::{col, icon, oklch, row, text, Color, El, Tx};
use rune_kit::shell::{RowStatus, Sidebar, SidebarRow, SidebarSection};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    SegmentedControl, TextInput,
};
use rune_theme_opencode::icons;

use crate::model::{
    GitHubPullRequestSummary, InboxFilter, RemoteConnectionState, RemoteReviewStatus,
    ReviewRequestType, SearchMode,
};
use crate::state::{ActiveModal, AppState, Screen};
use crate::view::settings::{remote_connection_pill, remote_review_pill};
use crate::view::skeleton_bar;

pub fn view(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let has_query = !s.search_edit.text.trim().is_empty();

    // 1. Search field (filters inbox live on every keystroke; Enter/Search queries GitHub)
    let mut search_builder = TextInput::new(&s.search_edit)
        .placeholder(s.search_mode.placeholder())
        .leading_icon(k.glyph.search)
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.search_edit)
        .on_submit(|s: &mut AppState, _| s.run_search())
        .on_action(|s: &mut AppState, _| s.clear_inbox_filters());
    if has_query {
        search_builder = search_builder.trailing(
            Button::new("Search")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.run_search())
                .build(k)
                .key("inbox-remote-search-btn"),
        );
    }
    let search_input = search_builder.build(k).key("sidebar-search");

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
                if mode == SearchMode::Smart {
                    s.selected_repo_filter = None;
                    s.selected_author_filter = None;
                    s.selected_reviewer_filter = None;
                }
                if s.search_results.is_some() && !s.search_edit.text.trim().is_empty() {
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

    // 2. Single-pass filtered PRs + Direct/Team counts + quick facet chips
    let (query_matched, direct_count, team_count, prs) = s.filtered_prs_with_counts();
    let total_for_type_tabs = direct_count + team_count;

    let mut facet_chips: Vec<El> = Vec::new();
    if s.search_mode == SearchMode::Repo || s.selected_repo_filter.is_some() {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for pr in &query_matched {
            if let Some((_, count)) = counts.iter_mut().find(|(r, _)| r == &pr.repo) {
                *count += 1;
            } else {
                counts.push((pr.repo.clone(), 1));
            }
        }
        if counts.len() > 1 || s.selected_repo_filter.is_some() {
            facet_chips.push(filter_chip(
                k,
                "facet-repo-all",
                "All repos".to_string(),
                s.selected_repo_filter.is_none(),
                |s: &mut AppState| s.selected_repo_filter = None,
            ));
            for (repo, count) in counts.iter().take(10) {
                let short_name = repo.split('/').nth(1).unwrap_or(repo);
                let duplicate_short = counts
                    .iter()
                    .filter(|(other, _)| other.split('/').nth(1).unwrap_or(other) == short_name)
                    .count()
                    > 1;
                let label = if duplicate_short {
                    format!("{repo} ({count})")
                } else {
                    format!("{short_name} ({count})")
                };
                let active = s.selected_repo_filter.as_deref() == Some(repo.as_str());
                let target = repo.clone();
                facet_chips.push(filter_chip(
                    k,
                    format!("facet-repo-{repo}"),
                    label,
                    active,
                    move |s: &mut AppState| {
                        if s.selected_repo_filter.as_deref() == Some(target.as_str()) {
                            s.selected_repo_filter = None;
                        } else {
                            s.selected_repo_filter = Some(target.clone());
                        }
                    },
                ));
            }
        }
    } else if s.search_mode == SearchMode::Author || s.selected_author_filter.is_some() {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for pr in &query_matched {
            if let Some((_, count)) = counts
                .iter_mut()
                .find(|(a, _)| a.eq_ignore_ascii_case(&pr.author))
            {
                *count += 1;
            } else {
                counts.push((pr.author.clone(), 1));
            }
        }
        if counts.len() > 1 || s.selected_author_filter.is_some() {
            facet_chips.push(filter_chip(
                k,
                "facet-author-all",
                "All authors".to_string(),
                s.selected_author_filter.is_none(),
                |s: &mut AppState| s.selected_author_filter = None,
            ));
            for (author, count) in counts.into_iter().take(8) {
                let active = s
                    .selected_author_filter
                    .as_deref()
                    .is_some_and(|cur| cur.eq_ignore_ascii_case(&author));
                let target = author.clone();
                facet_chips.push(filter_chip(
                    k,
                    format!("facet-author-{author}"),
                    format!("@{author} ({count})"),
                    active,
                    move |s: &mut AppState| {
                        if s.selected_author_filter
                            .as_deref()
                            .is_some_and(|cur| cur.eq_ignore_ascii_case(&target))
                        {
                            s.selected_author_filter = None;
                        } else {
                            s.selected_author_filter = Some(target.clone());
                        }
                    },
                ));
            }
        }
    } else if s.search_mode == SearchMode::ReviewRequested || s.selected_reviewer_filter.is_some() {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for pr in &query_matched {
            for rev in &pr.requested_reviewers {
                if let Some((_, count)) = counts
                    .iter_mut()
                    .find(|(r, _)| r.eq_ignore_ascii_case(rev))
                {
                    *count += 1;
                } else {
                    counts.push((rev.clone(), 1));
                }
            }
        }
        if !counts.is_empty() || s.selected_reviewer_filter.is_some() {
            facet_chips.push(filter_chip(
                k,
                "facet-reviewer-all",
                "All reviewers".to_string(),
                s.selected_reviewer_filter.is_none(),
                |s: &mut AppState| s.selected_reviewer_filter = None,
            ));
            for (rev, count) in counts.into_iter().take(8) {
                let active = s
                    .selected_reviewer_filter
                    .as_deref()
                    .is_some_and(|cur| cur.eq_ignore_ascii_case(&rev));
                let target = rev.clone();
                facet_chips.push(filter_chip(
                    k,
                    format!("facet-reviewer-{rev}"),
                    format!("{rev} ({count})"),
                    active,
                    move |s: &mut AppState| {
                        if s.selected_reviewer_filter
                            .as_deref()
                            .is_some_and(|cur| cur.eq_ignore_ascii_case(&target))
                        {
                            s.selected_reviewer_filter = None;
                        } else {
                            s.selected_reviewer_filter = Some(target.clone());
                        }
                    },
                ));
            }
        }
    }

    let seg_labels = [
        format!("All ({total_for_type_tabs})"),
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

    // 3. Header title row with Refresh & Reset Filters
    let is_remote_searching = has_query && s.search_results.is_some();
    let has_active_filter = s.has_active_inbox_filter();
    let header_title = if is_remote_searching {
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
    if has_active_filter {
        header_actions = header_actions.child(
            Button::new("Reset")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.clear_inbox_filters())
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

    let mut header_block = col()
        .key("sidebar-controls")
        .w_full()
        .gap(8.0)
        .pb(6.0)
        .child(header_bar)
        .child(search_input)
        .child(mode_pills);
    if !facet_chips.is_empty() {
        header_block = header_block.child(
            row()
                .key("sidebar-facet-chips")
                .w_full()
                .gap(4.0)
                .flex_wrap()
                .center_y()
                .children(facet_chips),
        );
    }
    header_block = header_block.child(filter_seg);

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

    let remote_footer_row = row()
        .key("sidebar-remote-status")
        .role("button")
        .label("Remote pre-reviewer status")
        .w_full()
        .px(6.0)
        .py(4.0)
        .radius(k.radius.sm)
        .hover(c.hover)
        .center_y()
        .justify_between()
        .gap(6.0)
        .on_press(|s: &mut AppState| s.screen = Screen::Settings)
        .child(
            row()
                .gap(6.0)
                .min_w(0.0)
                .shrink()
                .center_y()
                .child(icon(&icons::SERVER, 12.0).color(match &s.remote_connection {
                    RemoteConnectionState::Connected => c.success.fg,
                    RemoteConnectionState::Connecting => c.info.fg,
                    RemoteConnectionState::Error(_) => c.danger.fg,
                    RemoteConnectionState::Disconnected => c.icon_muted,
                }))
                .child(
                    text(if s.is_remote_configured() {
                        "Remote server"
                    } else {
                        "Pre-reviewer"
                    })
                    .font(k.ty.small_medium)
                    .color(c.text_muted)
                    .truncate(),
                ),
        )
        .child(remote_connection_pill(s, k));

    let footer_bar = col()
        .key("sidebar-footer")
        .w_full()
        .gap(6.0)
        .pt(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], c.border_weak)
        .child(remote_footer_row)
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
            let mut empty_box = col()
                .key("inbox-empty")
                .w_full()
                .padding(16.0)
                .gap(8.0)
                .radius(k.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_weak)
                .child(text(empty_msg).font(k.ty.small).color(c.text_muted).wrap());
            if has_query || has_active_filter {
                let mut actions = row().gap(6.0).flex_wrap();
                if has_query && !s.search_loading {
                    actions = actions.child(
                        Button::new("Search GitHub")
                            .variant(ButtonVariant::Neutral)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut AppState| s.run_search())
                            .build(k)
                            .key("inbox-empty-remote-search"),
                    );
                }
                if has_active_filter {
                    actions = actions.child(
                        Button::new("Reset filters")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut AppState| s.clear_inbox_filters())
                            .build(k)
                            .key("inbox-empty-reset"),
                    );
                }
                empty_box = empty_box.child(actions);
            }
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

        // Group pull requests by repository cleanly at startup and while browsing
        let mut groups: Vec<(&str, Vec<&GitHubPullRequestSummary>)> = Vec::new();
        for pr in prs {
            if let Some((_, group_list)) = groups.iter_mut().find(|(r, _)| *r == pr.repo) {
                group_list.push(pr);
            } else {
                groups.push((pr.repo.as_str(), vec![pr]));
            }
        }

        for (repo_name, group_prs) in groups {
            let repo_toggle = repo_name.to_string();
            let collapsed = s.collapsed_repo_sections.contains(repo_name);
            let mut section = SidebarSection::new(repo_name)
                .key(format!("repo-section-{repo_name}"))
                .count(group_prs.len())
                .collapsed(collapsed)
                .on_toggle(move |s: &mut AppState, _| {
                    s.toggle_repo_section(&repo_toggle);
                });

            for pr in group_prs {
                let pr_key = pr.key();
                let repo = pr.repo.clone();
                let number = pr.number;
                let selected = s.selected_pr_key.as_deref() == Some(pr_key.as_str());
                let generating = s.review_generating_key.as_deref() == Some(pr_key.as_str());
                let remote_status = s
                    .remote_inbox_item(&pr_key)
                    .map(|item| item.review_status)
                    .unwrap_or(RemoteReviewStatus::None);

                let subtitle = format!(
                    "#{} · @{}{}",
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

                if let Some(pill) = remote_review_pill(k, remote_status) {
                    r = r.trailing(pill.key(format!("pr-remote-pill-{pr_key}")));
                }

                if generating || remote_status == RemoteReviewStatus::Reviewing {
                    r = r.status(RowStatus::Busy);
                } else if pr.review_request_type == ReviewRequestType::Direct && !pr.is_draft {
                    r = r.status(RowStatus::Unread);
                }

                section = section.row(r.build(k).key(format!("pr-row-{pr_key}")));
            }

            sb = sb.section(section);
        }
    }

    sb.build(k)
}

fn filter_chip(
    k: &Kit,
    key_id: impl Into<String>,
    label: String,
    active: bool,
    on_press: impl Fn(&mut AppState) + 'static,
) -> El {
    let c = &k.c;
    row()
        .key(key_id.into())
        .role("button")
        .label(label.clone())
        .h(20.0)
        .px(7.0)
        .radius(4.0)
        .center()
        .fill(if active { c.layer_03 } else { c.layer_01 })
        .border(
            0.5,
            if active {
                c.border_focus
            } else {
                c.border_weak
            },
        )
        .hover(c.hover)
        .on_press(on_press)
        .child(
            text(label)
                .font(k.ty.small_medium)
                .color(if active { c.text_base } else { c.text_muted })
                .truncate(),
        )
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
