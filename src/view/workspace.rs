use rune::{col, el, icon, row, text, El, ScrollSpec, Tx};
use rune_kit::shell::{self, Toolbar};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    Menu, MenuItem, Placement, SegmentedControl, Select, SelectAppearance,
};
use rune_theme_opencode::icons;

use crate::model::{
    RemoteReviewStatus, ReviewSeverity, ReviewSource, TranscriptEntry, TranscriptKind,
};
use crate::state::{AppState, WorkspaceTab};
use crate::view::{changes, mono_small, overview, review_tab, severity_pill, verdict_pill};

pub fn toolbar(s: &AppState, k: &Kit, layer: &mut Vec<El>) -> Toolbar {
    let title = match (&s.active_pr, &s.selected_pr_key) {
        (Some(pr), _) => format!("{} #{}", pr.repo, pr.pull_request_number),
        (None, Some(key)) => key.replace('#', " #"),
        (None, None) => "Reviewer Agent".to_string(),
    };

    let is_generating = s.review_generating_key.is_some();
    let remote_configured = s.is_remote_configured();
    let remote_busy = s.active_pr_remote_status.is_in_progress();
    let has_cloud_review = s.has_cloud_review();
    let has_local_review = s.has_local_review();
    let default_source = s.default_review_source();

    let mut actions = row().gap(6.0).center_y();

    if let Some(pr) = &s.active_pr {
        let url = pr.url.clone();
        let repo = pr.repo.clone();
        let num = pr.pull_request_number;

        actions = actions
            .child(
                IconButton::new(&icons::REFRESH)
                    .variant(IconButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .help("Refresh pull request details & diff")
                    .on_press(move |s: &mut AppState| {
                        s.select_pull_request(&repo, num, true);
                    })
                    .build(k)
                    .key("toolbar-refresh-pr"),
            )
            .child(
                IconButton::new(&icons::SQUARE_ARROW_TOP_RIGHT)
                    .variant(IconButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .help("Open pull request on GitHub")
                    .on_press_tx(move |_: &mut AppState, tx: &mut Tx| {
                        let _ = tx.open_url(&url);
                    })
                    .build(k)
                    .key("toolbar-open-github"),
            );
    }

    if s.active_review.is_some() {
        actions = actions.child(
            IconButton::new(&icons::DOWNLOAD)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .help("Export AI review as Markdown (.md)")
                .on_press(|s: &mut AppState| s.trigger_export_review())
                .build(k)
                .key("toolbar-export-md"),
        );
    }

    if is_generating {
        actions = actions.child(
            Button::new("Stop")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.cancel_generate_review(tx))
                .build(k)
                .key("toolbar-cancel-review"),
        );
    }

    let review_control = if remote_configured {
        let primary_label = if is_generating {
            "Reviewing…"
        } else if remote_busy {
            "Pre-reviewing…"
        } else if default_source == ReviewSource::Cloud {
            "Re-run Pre-review"
        } else if has_local_review {
            "Re-run Review"
        } else {
            "Run Review"
        };

        let local_agent_model = match s
            .settings
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            Some(model) => format!("{} ({model})", s.settings.code_agent.label()),
            None => s.settings.code_agent.label().to_string(),
        };
        let codebase_mode = if s.settings.enable_local_codebase {
            "Worktree"
        } else {
            "Diff only"
        };
        let local_desc = format!("{local_agent_model} · {codebase_mode}");

        let primary_btn = Button::new(primary_label)
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Regular)
            .icon(&icons::BRAIN)
            .disabled(s.active_pr.is_none() || remote_busy || is_generating)
            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                s.review_menu_open = false;
                if default_source == ReviewSource::Cloud {
                    s.trigger_remote_rereview(tx);
                } else {
                    s.start_generate_review(tx);
                }
            })
            .build(k)
            .key("toolbar-run-review");

        let menu_trigger = IconButton::new(k.glyph.chevron_down)
            .variant(IconButtonVariant::Submit)
            .control_size(ControlSize::Regular)
            .help("Review options")
            .disabled(s.active_pr.is_none())
            .on_press(|s: &mut AppState| {
                s.review_menu_open = !s.review_menu_open;
            })
            .build(k)
            .key("toolbar-review-menu-btn");

        let local_item_label = if has_local_review {
            "Re-run Local Review"
        } else {
            "Run Local Review"
        };
        let local_item_desc = match s.cloud_review_for_active_pr() {
            Some(cloud) if cloud.findings.is_empty() => {
                format!("{local_desc} · uses pre-review context")
            }
            Some(cloud) => {
                format!(
                    "{local_desc} · builds on {} pre-review finding(s)",
                    cloud.findings.len()
                )
            }
            None => local_desc,
        };

        let review_menu = Menu::new("toolbar-review-menu")
            .placement(Placement::BottomEnd)
            .min_width(260.0)
            .open(s.review_menu_open)
            .on_close(|s: &mut AppState| s.review_menu_open = false)
            .trigger(menu_trigger)
            .item(
                MenuItem::new(local_item_label)
                    .icon(&icons::TERMINAL)
                    .description(local_item_desc)
                    .disabled(is_generating)
                    .on_select_tx(|s: &mut AppState, tx: &mut Tx| {
                        s.review_menu_open = false;
                        s.start_generate_review(tx);
                    }),
            )
            .item(
                MenuItem::new(if has_cloud_review {
                    "Re-run Pre-review"
                } else {
                    "Run Pre-review"
                })
                .icon(&icons::SERVER)
                .description("Cloud triage server")
                .disabled(remote_busy || is_generating)
                .on_select_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.review_menu_open = false;
                    s.trigger_remote_rereview(tx);
                }),
            )
            .build(k, layer);

        row()
            .gap(2.0)
            .center_y()
            .child(primary_btn)
            .child(review_menu)
    } else {
        let local_label = if is_generating {
            "Reviewing…"
        } else if has_local_review {
            "Re-run Review"
        } else {
            "Run Review"
        };
        Button::new(local_label)
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Regular)
            .icon(&icons::BRAIN)
            .disabled(s.active_pr.is_none() || is_generating)
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.start_generate_review(tx);
            })
            .build(k)
            .key("toolbar-run-review")
    };

    actions = actions
        .child(review_control)
        .child(
            IconButton::new(&shell::INSPECTOR)
                .variant(IconButtonVariant::GhostMuted)
                .expanded(s.inspector.is_open())
                .help(if s.inspector.is_open() {
                    "Hide inspector (⌥⌘I)"
                } else {
                    "Show inspector (⌥⌘I)"
                })
                .on_press(|s: &mut AppState| s.inspector.toggle())
                .build(k)
                .key("toolbar-inspector-toggle"),
        );

    Toolbar::new().title(title).trailing(actions)
}

pub fn view(s: &AppState, k: &Kit, layer: &mut Vec<El>) -> El {
    let c = &k.c;

    if s.pr_loading && s.active_pr.is_none() {
        let title = s
            .selected_pr_summary
            .as_ref()
            .map(|p| p.title.clone())
            .or_else(|| s.selected_pr_key.clone())
            .unwrap_or_else(|| "Loading pull request...".to_string());
        let subtitle_author = s
            .selected_pr_summary
            .as_ref()
            .map(|p| format!("@{}", p.author))
            .unwrap_or_else(|| "Fetching details...".to_string());
        let is_draft = s
            .selected_pr_summary
            .as_ref()
            .is_some_and(|p| p.is_draft);

        let selected_tab = match s.active_tab {
            WorkspaceTab::Overview => Some(0),
            WorkspaceTab::Changes => Some(1),
            WorkspaceTab::Review => Some(2),
        };
        let tab_labels = [
            "Overview".to_string(),
            "Changes".to_string(),
            "AI Review".to_string(),
        ];
        let tab_switcher = SegmentedControl::new(&tab_labels, selected_tab)
            .label("Workspace view")
            .fit()
            .on_pick(|s: &mut AppState, idx, _| {
                s.active_tab = match idx {
                    0 => WorkspaceTab::Overview,
                    2 => WorkspaceTab::Review,
                    _ => WorkspaceTab::Changes,
                };
            })
            .build(k)
            .key("workspace-tabs-loading");

        let subheader = col()
            .key("pr-subheader-loading")
            .w_full()
            .px(16.0)
            .py(10.0)
            .gap(8.0)
            .fill(c.layer_01)
            .border_sides([0.0, 0.0, 1.0, 0.0], c.border_weak)
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .center_y()
                    .justify_between()
                    .child(
                        text(title)
                            .font(k.ty.body_medium)
                            .color(c.text_base)
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(tab_switcher),
            )
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(
                        Badge::new(if is_draft { "DRAFT" } else { "OPEN" })
                            .variant(if is_draft {
                                BadgeVariant::Subtle
                            } else {
                                BadgeVariant::Neutral
                            })
                            .build(k),
                    )
                    .child(
                        text(subtitle_author)
                            .font(k.ty.small_medium)
                            .color(c.text_muted),
                    )
                    .child(
                        row()
                            .gap(6.0)
                            .center_y()
                            .child(icon(&icons::REFRESH, 12.0).color(c.info.fg))
                            .child(
                                text("Loading PR details & diff from GitHub...")
                                    .font(k.ty.small)
                                    .color(c.info.fg),
                            ),
                    ),
            );

        let body = match s.active_tab {
            WorkspaceTab::Overview => overview::loading_view(k),
            WorkspaceTab::Changes => changes::loading_view(k),
            WorkspaceTab::Review => col()
                .w_full()
                .h_full()
                .center()
                .gap(8.0)
                .child(
                    text("Loading pull request details...")
                        .font(k.ty.body_medium)
                        .color(c.text_muted),
                ),
        };

        return col()
            .key("workspace-loading")
            .w_full()
            .h_full()
            .min_h(0.0)
            .fill(c.bg_base)
            .child(subheader)
            .child(body.grow(1.0).min_h(0.0));
    }

    let Some(pr) = &s.active_pr else {
        if let Some(err) = &s.pr_error {
            let mut err_card = col()
                .key("workspace-error")
                .w(460.0)
                .padding(20.0)
                .gap(10.0)
                .radius(k.radius.lg)
                .fill(c.layer_01)
                .border(1.0, c.danger.border)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(icon(&icons::WARNING, 16.0).color(c.danger.fg))
                        .child(
                            text("Failed to load pull request")
                                .font(k.ty.body_medium)
                                .color(c.danger.fg),
                        ),
                )
                .child(text(err.clone()).font(k.ty.small).color(c.text_base).wrap());

            if let Some(key) = &s.selected_pr_key
                && let Some((repo, num_str)) = key.rsplit_once('#')
                && let Ok(num) = num_str.parse::<u64>()
            {
                let repo = repo.to_string();
                err_card = err_card.child(
                    Button::new("Retry")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .icon(&icons::REFRESH)
                        .on_press(move |s: &mut AppState| {
                            s.select_pull_request(&repo, num, true);
                        })
                        .build(k)
                        .key("workspace-retry-pr"),
                );
            }

            return col().w_full().h_full().center().child(err_card);
        }

        return col()
            .key("workspace-empty")
            .w_full()
            .h_full()
            .center()
            .gap(10.0)
            .padding(24.0)
            .child(icon(&icons::REVIEW, 28.0).color(c.icon_muted))
            .child(
                text("Select a pull request to begin review")
                    .font(k.ty.body_medium)
                    .color(c.text_base),
            )
            .child(
                text("Choose a PR from the inbox on the left or paste a GitHub PR URL into the search bar.")
                    .font(k.ty.ui)
                    .color(c.text_muted),
            );
    };

    // Sub-header with PR title, branches, diff stats, and WorkspaceTab SegmentedControl
    let findings_count = s
        .active_review
        .as_ref()
        .map(|r| r.findings.len())
        .unwrap_or(0);
    let tab_labels = [
        "Overview".to_string(),
        format!("Changes ({})", pr.changed_files_count),
        if findings_count > 0 {
            format!("AI Review ({findings_count})")
        } else {
            "AI Review".to_string()
        },
    ];
    let selected_tab = match s.active_tab {
        WorkspaceTab::Overview => Some(0),
        WorkspaceTab::Changes => Some(1),
        WorkspaceTab::Review => Some(2),
    };

    let tab_switcher = SegmentedControl::new(&tab_labels, selected_tab)
        .label("Workspace view")
        .fit()
        .on_pick(|s: &mut AppState, idx, _| {
            s.active_tab = match idx {
                0 => WorkspaceTab::Overview,
                2 => WorkspaceTab::Review,
                _ => WorkspaceTab::Changes,
            };
        })
        .build(k)
        .key("workspace-tabs");

    let mut meta_row = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(
            Badge::new(if pr.is_draft {
                "DRAFT"
            } else {
                pr.state.as_str()
            })
            .variant(if pr.is_draft {
                BadgeVariant::Subtle
            } else {
                BadgeVariant::Neutral
            })
            .build(k),
        )
        .child(
            text(format!("@{}", pr.author))
                .font(k.ty.small_medium)
                .color(c.text_muted),
        )
        .child(
            row()
                .gap(4.0)
                .center_y()
                .px(6.0)
                .h(20.0)
                .radius(4.0)
                .fill(c.layer_02)
                .child(icon(&icons::BRANCH, 12.0).color(c.icon_muted))
                .child(
                    text(format!("{} → {}", pr.head_ref_name, pr.base_ref_name))
                        .font(mono_small(k))
                        .color(c.text_base),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    text(format!("+{}", pr.additions))
                        .font(mono_small(k))
                        .color(c.success.fg),
                )
                .child(
                    text(format!("\u{2212}{}", pr.deletions))
                        .font(mono_small(k))
                        .color(c.danger.fg),
                ),
        );

    if s.active_tab != crate::state::WorkspaceTab::Review
        && let Some(review) = &s.active_review
    {
        meta_row = meta_row.child(verdict_pill(k, review.verdict_recommendation));
        if review.severity != ReviewSeverity::Info {
            meta_row = meta_row.child(severity_pill(k, review.severity));
        }
    }

    let subheader = col()
        .key("pr-subheader")
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .fill(c.layer_01)
        .border_sides([0.0, 0.0, 1.0, 0.0], c.border_weak)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .justify_between()
                .child(
                    text(pr.title.clone())
                        .font(k.ty.body_medium)
                        .color(c.text_base)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                )
                .child(tab_switcher),
        )
        .child(
            row()
                .w_full()
                .flex_wrap()
                .center_y()
                .justify_between()
                .gap(8.0)
                .child(meta_row)
                .child({
                    let mut right_controls = row().gap(8.0).center_y();
                    if s.settings.custom_instructions.len() > 1 {
                        let option_names: Vec<String> = s
                            .settings
                            .custom_instructions
                            .iter()
                            .map(|i| i.name.clone())
                            .collect();
                        let current_name = s
                            .selected_instruction_id
                            .as_deref()
                            .and_then(|id| {
                                s.settings
                                    .custom_instructions
                                    .iter()
                                    .find(|i| i.id == id)
                                    .map(|i| i.name.clone())
                            })
                            .or_else(|| option_names.first().cloned());
                        right_controls = right_controls.child(
                            Select::new("instruction-select", &option_names)
                                .appearance(SelectAppearance::Inline)
                                .width(220.0)
                                .current(current_name.as_deref())
                                .open(s.instruction_select_open)
                                .label("Reviewer instructions")
                                .on_toggle(|s: &mut AppState| {
                                    s.instruction_select_open = !s.instruction_select_open;
                                })
                                .on_close(|s: &mut AppState| {
                                    s.instruction_select_open = false;
                                })
                                .on_choose(|s: &mut AppState, val: &str, _| {
                                    if let Some(id) = s
                                        .settings
                                        .custom_instructions
                                        .iter()
                                        .find(|i| i.name == val)
                                        .map(|i| i.id.clone())
                                    {
                                        s.select_instruction(id);
                                    } else {
                                        s.instruction_select_open = false;
                                    }
                                })
                                .build(k, layer),
                        );
                    }
                    let remote_reviewing =
                        s.active_pr_remote_status == RemoteReviewStatus::Reviewing;
                    let transcript_label = if s.activity_drawer_open {
                        "Hide Transcript".to_string()
                    } else if s.review_generating_key.is_some() || remote_reviewing {
                        if s.review_transcript.is_empty() {
                            "Streaming...".to_string()
                        } else {
                            format!("Streaming ({})", s.review_transcript.len())
                        }
                    } else {
                        "Transcript".to_string()
                    };
                    right_controls.child(
                        Button::new(transcript_label)
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .icon(&icons::TERMINAL)
                        .on_press(|s: &mut AppState| {
                            s.activity_drawer_open = !s.activity_drawer_open;
                        })
                        .build(k)
                        .key("toggle-activity-drawer"),
                    )
                }),
        );

    let body = match s.active_tab {
        WorkspaceTab::Overview => overview::view(s, k),
        WorkspaceTab::Changes => changes::view(s, k),
        WorkspaceTab::Review => review_tab::view(s, k, layer),
    };

    let mut root = col()
        .key("workspace-column")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(c.bg_base)
        .child(subheader);

    if s.pr_loading || s.diff_loading {
        let msg = if s.pr_loading {
            format!(
                "Refreshing {} from GitHub...",
                s.selected_pr_key.as_deref().unwrap_or("pull request")
            )
        } else {
            format!(
                "Loading unified diff for {}...",
                s.selected_pr_key.as_deref().unwrap_or("pull request")
            )
        };
        root = root.child(
            row()
                .key("workspace-pr-loading-banner")
                .w_full()
                .px(16.0)
                .py(6.0)
                .gap(8.0)
                .center_y()
                .fill(c.info.bg)
                .border_sides([0.0, 0.0, 1.0, 0.0], c.info.border)
                .child(icon(&icons::REFRESH, 13.0).color(c.info.fg))
                .child(
                    text(msg)
                        .font(k.ty.small_medium)
                        .color(c.info.fg),
                ),
        );
    }

    if let Some(err) = &s.pr_error {
        let mut banner = row()
            .key("workspace-pr-error-banner")
            .w_full()
            .px(16.0)
            .py(8.0)
            .gap(10.0)
            .center_y()
            .justify_between()
            .fill(c.danger.bg)
            .border_sides([0.0, 0.0, 1.0, 0.0], c.danger.border)
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(icon(&icons::WARNING, 14.0).color(c.danger.fg))
                    .child(
                        text(format!("Failed to refresh PR: {err}"))
                            .font(k.ty.small)
                            .color(c.text_base)
                            .wrap(),
                    ),
            );
        if let Some(key) = &s.selected_pr_key
            && let Some((repo, num_str)) = key.rsplit_once('#')
            && let Ok(num) = num_str.parse::<u64>()
        {
            let repo = repo.to_string();
            banner = banner.child(
                Button::new("Retry")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .icon(&icons::REFRESH)
                    .on_press(move |s: &mut AppState| s.select_pull_request(&repo, num, true))
                    .build(k)
                    .key("banner-retry-pr"),
            );
        }
        root = root.child(banner);
    }

    root = root.child(body.grow(1.0).min_h(0.0));

    if s.activity_drawer_open {
        root = root.child(activity_drawer(s, k));
    }

    root
}

fn activity_drawer(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let is_generating = s.review_generating_key.is_some();
    let remote_reviewing = s.active_pr_remote_status == RemoteReviewStatus::Reviewing;
    let active_stream = is_generating || remote_reviewing;
    let status_text = if is_generating {
        format!(
            "Streaming review with {} ({} bytes received)...",
            s.settings.code_agent.label(),
            s.review_stream_bytes
        )
    } else if remote_reviewing {
        format!(
            "Remote server reviewing ({} steps)...",
            s.review_transcript.len()
        )
    } else {
        format!(
            "Agent Transcript ({} steps)",
            s.review_transcript.len()
        )
    };

    let header = row()
        .w_full()
        .px(14.0)
        .py(6.0)
        .fill(c.layer_02)
        .border_sides([0.0, 0.0, 1.0, 0.0], c.border_weak)
        .center_y()
        .justify_between()
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(icon(&icons::TERMINAL, 14.0).color(if active_stream {
                    c.text_accent
                } else {
                    c.icon_muted
                }))
                .child(text(status_text).font(k.ty.small_medium).color(c.text_base)),
        )
        .child({
            let mut header_actions = row().gap(6.0).center_y();
            if is_generating {
                header_actions = header_actions.child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.cancel_generate_review(tx))
                        .build(k)
                        .key("drawer-cancel-review"),
                );
            }
            header_actions.child(
                IconButton::new(k.glyph.close)
                    .variant(IconButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .help("Hide transcript drawer")
                    .on_press(|s: &mut AppState| s.activity_drawer_open = false)
                    .build(k)
                    .key("close-activity-drawer"),
            )
        });

    let mut list = col().w_full().padding(12.0).gap(8.0);
    if s.review_transcript.is_empty() {
        list = list.child(
            text("Waiting for agent stream events...")
                .font(mono_small(k))
                .color(c.text_faint),
        );
    } else {
        for (idx, entry) in s.review_transcript.iter().enumerate() {
            list = list.child(transcript_row(idx, entry, k));
        }
    }

    col()
        .key("activity-drawer")
        .w_full()
        .h(184.0)
        .min_h(0.0)
        .fill(c.layer_01)
        .border_sides([1.0, 0.0, 0.0, 0.0], c.border_base)
        .child(header)
        .child(
            col()
                .w_full()
                .scroll(ScrollSpec { stick_bottom: true })
                .child(list)
                .grow(1.0)
                .min_h(0.0),
        )
}

fn transcript_row(idx: usize, entry: &TranscriptEntry, k: &Kit) -> El {
    let c = &k.c;
    let (tag, tag_color) = match &entry.kind {
        TranscriptKind::Prompt => ("PROMPT", c.info.fg),
        TranscriptKind::Status => ("STATUS", c.text_muted),
        TranscriptKind::Thought => ("THINK", c.text_accent),
        TranscriptKind::Check { .. } => ("CHECK", c.success.fg),
        TranscriptKind::Finding { .. } => ("FINDING", c.warning.fg),
        TranscriptKind::Summary => ("SUMMARY", c.success.fg),
        TranscriptKind::Output => ("OUTPUT", c.text_muted),
    };

    let mut body = col().grow(1.0).shrink().min_w(0.0).gap(3.0);

    if let TranscriptKind::Check {
        target: Some(target),
    } = &entry.kind
    {
        body = body.child(
            row()
                .self_start()
                .min_w(0.0)
                .shrink()
                .px(6.0)
                .py(1.0)
                .radius(4.0)
                .fill(c.layer_02)
                .child(
                    text(target.clone())
                        .font(mono_small(k))
                        .color(c.text_muted)
                        .truncate_head()
                        .min_w(0.0)
                        .shrink(),
                ),
        );
    }

    body = body.child(
        text(entry.text.clone())
            .font(k.ty.small)
            .color(c.text_base)
            .w_full()
            .wrap(),
    );

    row()
        .key(format!("tx-row-{idx}"))
        .w_full()
        .gap(8.0)
        .items_start()
        .child(
            el().w(58.0).pt(1.0).child(
                text(tag)
                    .font(mono_small(k))
                    .color(tag_color),
            ),
        )
        .child(body)
}
