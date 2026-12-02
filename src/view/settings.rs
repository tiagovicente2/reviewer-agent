use std::collections::BTreeSet;

use rune::{col, icon, row, text, Color, El, FileDialogOptions, TextEdit, Tx};
use rune_kit::shell::Page;
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    SegmentedControl, StateColors, Switch, TextInput,
};
use rune_theme_opencode::icons;

use crate::agent::{list_agent_availability, list_available_models_refresh};
use crate::github::check_auth_status_uncached;
use crate::model::{
    CodeAgent, ColorMode, ModelOption, RemoteConnectionState, RemoteReviewStatus, ReviewLanguage,
    Tone,
};
use crate::state::{ActiveModal, AppState, BackgroundMsg, Screen, SettingsTab};
use crate::storage::save_app_settings_async;
use crate::view::{mono_small, scroll_y};

pub fn view(s: &AppState, k: &Kit, inset: f32, _layer: &mut Vec<El>) -> El {
    let c = &k.c;
    let dirty = s.is_settings_dirty();

    let back = Button::new("Back")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .icon(&icons::ARROW_LEFT)
        .on_press(|s: &mut AppState| {
            if s.is_settings_dirty() {
                s.modal = ActiveModal::ConfirmDiscardSettings;
            } else {
                s.screen = Screen::Workspace;
            }
        })
        .build(k)
        .key("settings-back-btn");

    let save_btn = Button::new("Save Changes")
        .variant(ButtonVariant::Submit)
        .control_size(ControlSize::Regular)
        .icon(&icons::CHECK)
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
            s.persist_settings(tx);
        })
        .build(k)
        .key("settings-save-btn");

    let trailing = row()
        .gap(10.0)
        .center_y()
        .child(
            text(if dirty { "Unsaved changes" } else { "Saved" })
                .font(k.ty.small)
                .color(if dirty { c.warning.fg } else { c.text_faint }),
        )
        .child(save_btn);

    let nav_items = col()
        .w_full()
        .gap(4.0)
        .child(nav_item(
            s,
            k,
            SettingsTab::General,
            "settings-nav-general",
            "General",
            &icons::SLIDERS,
        ))
        .child(nav_item(
            s,
            k,
            SettingsTab::Agent,
            "settings-nav-agent",
            "Agent & Models",
            &icons::BRAIN,
        ))
        .child(nav_item(
            s,
            k,
            SettingsTab::Workspace,
            "settings-nav-workspace",
            "Codebase & Export",
            &icons::FOLDER,
        ))
        .child(nav_item(
            s,
            k,
            SettingsTab::Instructions,
            "settings-nav-instructions",
            "Instructions",
            &icons::REVIEW,
        ));

    let nav_rail = col()
        .key("settings-nav-rail")
        .w(212.0)
        .h_full()
        .min_h(0.0)
        .padding(12.0)
        .gap(4.0)
        .fill(c.layer_01)
        .border_sides([0.0, 1.0, 0.0, 0.0], c.border_weak)
        .justify_between()
        .child(nav_items)
        .child(
            col()
                .w_full()
                .pt(8.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], c.border_weak)
                .child(
                    Button::new("Setup Wizard")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .icon(&icons::REVIEW)
                        .on_press(|s: &mut AppState| {
                            s.open_onboarding();
                        })
                        .build(k)
                        .key("settings-open-onboarding-btn"),
                ),
        );

    let mut pane_cards = col().w_full().max_w(980.0).gap(16.0);
    match s.settings_tab {
        SettingsTab::General => {
            pane_cards = pane_cards
                .child(remote_card(s, k))
                .child(appearance_card(s, k));
        }
        SettingsTab::Agent => {
            pane_cards = pane_cards
                .child(agent_card_grid(s, k))
                .child(model_picker_card(s, k));
        }
        SettingsTab::Workspace => {
            pane_cards = pane_cards
                .child(advanced_worktrees_card(s, k))
                .child(advanced_export_card(s, k))
                .child(advanced_cache_card(s, k));
        }
        SettingsTab::Instructions => {
            pane_cards = pane_cards.child(advanced_instructions_card(s, k));
        }
    }

    let content_pane = scroll_y(
        col()
            .key("settings-scroll-inner")
            .w_full()
            .padding(24.0)
            .child(pane_cards),
    )
    .key("settings-scroll")
    .grow(1.0)
    .w_full()
    .h_full()
    .min_h(0.0);

    let body = row()
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(nav_rail)
        .child(content_pane);

    Page::new(body)
        .title("Settings")
        .leading(back)
        .trailing(trailing)
        .titlebar_inset(inset)
        .frame_inset(8.0)
        .toolbar_in_panel()
        .build(k)
}

fn nav_item(
    s: &AppState,
    k: &Kit,
    tab: SettingsTab,
    key_name: &str,
    label: &str,
    icon_data: &'static rune::Icon,
) -> El {
    let c = &k.c;
    let active = s.settings_tab == tab;
    row()
        .key(key_name)
        .role("button")
        .label(label)
        .w_full()
        .h(34.0)
        .px(10.0)
        .gap(8.0)
        .radius(k.radius.sm)
        .center_y()
        .fill(if active { c.layer_02 } else { Color::TRANSPARENT })
        .border(
            1.0,
            if active {
                c.border_weak
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(c.hover)
        .on_press(move |s: &mut AppState| {
            s.settings_tab = tab;
        })
        .child(
            icon(icon_data, 14.0).color(if active {
                c.text_accent
            } else {
                c.icon_muted
            }),
        )
        .child(
            text(label)
                .font(if active { k.ty.ui_medium } else { k.ty.ui })
                .color(if active { c.text_base } else { c.text_muted }),
        )
}

fn appearance_card(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let color_idx = match s.settings.color_mode {
        ColorMode::System => Some(0),
        ColorMode::Light => Some(1),
        ColorMode::Dark => Some(2),
    };
    let color_seg = SegmentedControl::new(&["System", "Light", "Dark"], color_idx)
        .label("Theme color mode")
        .fit()
        .on_pick(|s: &mut AppState, idx, _| {
            s.settings.color_mode = match idx {
                1 => ColorMode::Light,
                2 => ColorMode::Dark,
                _ => ColorMode::System,
            };
            save_app_settings_async(s.settings.clone());
        })
        .build(k)
        .key("settings-color-mode");

    let mut lang_row = row().w_full().gap(6.0).flex_wrap().center_y();
    for lang in ReviewLanguage::ALL {
        let active = s.settings.review_language == lang;
        lang_row = lang_row.child(
            row()
                .key(format!("lang-pill-{}", lang.as_str()))
                .role("button")
                .label(lang.label())
                .h(28.0)
                .px(10.0)
                .radius(k.radius.sm)
                .center()
                .fill(if active { c.layer_03 } else { c.bg_base })
                .border(
                    1.0,
                    if active {
                        c.border_focus
                    } else {
                        c.border_weak
                    },
                )
                .hover(c.hover)
                .on_press(move |s: &mut AppState| {
                    s.settings.review_language = lang;
                    save_app_settings_async(s.settings.clone());
                    s.sync_remote_preferences();
                })
                .child(
                    text(lang.label())
                        .font(k.ty.ui)
                        .color(if active { c.text_base } else { c.text_muted }),
                ),
        );
    }

    section_card(
        k,
        "appearance-card",
        "Appearance & Language",
        "Theme preference and AI review language.",
        col()
            .w_full()
            .gap(12.0)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .justify_between()
                    .child(
                        text("Theme")
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    )
                    .child(color_seg),
            )
            .child(
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        text("Review Language")
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    )
                    .child(lang_row),
            ),
    )
}

fn agent_card_grid(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let mut rows = col().w_full().gap(8.0);
    for pair in CodeAgent::ALL.chunks(2) {
        let mut grid_row = row().w_full().gap(8.0);
        for &agent in pair {
            let selected = s.settings.code_agent == agent;
            let avail = s.agents.iter().find(|a| a.id == agent);
            let ready = avail.is_some_and(|a| a.ready);
            let installed = avail.is_some_and(|a| a.installed);

            let status_badge = if ready {
                Badge::new("Ready").variant(BadgeVariant::Accent).build(k)
            } else if installed {
                Badge::new("Needs Auth")
                    .variant(BadgeVariant::Neutral)
                    .build(k)
            } else {
                Badge::new("Not Installed")
                    .variant(BadgeVariant::Subtle)
                    .build(k)
            };

            let reason_line = avail
                .and_then(|a| a.reason.as_deref())
                .unwrap_or(agent.description());

            let card = col()
                .key(format!("agent-card-{}", agent.as_str()))
                .role("button")
                .label(agent.label())
                .grow(1.0)
                .min_w(0.0)
                .padding(12.0)
                .gap(6.0)
                .radius(k.radius.sm)
                .fill(if selected { c.layer_02 } else { c.bg_base })
                .border(
                    1.0,
                    if selected {
                        c.border_focus
                    } else {
                        c.border_weak
                    },
                )
                .hover(c.hover)
                .on_press(move |s: &mut AppState| {
                    s.select_code_agent(agent);
                })
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .justify_between()
                        .gap(6.0)
                        .child(
                            row()
                                .gap(6.0)
                                .center_y()
                                .min_w(0.0)
                                .shrink()
                                .child(
                                    text(agent.label())
                                        .font(k.ty.ui_medium)
                                        .color(c.text_base)
                                        .truncate(),
                                )
                                .child(
                                    row()
                                        .px(5.0)
                                        .py(1.0)
                                        .radius(4.0)
                                        .fill(c.layer_03)
                                        .child(
                                            text(agent.binary_name())
                                                .font(mono_small(k))
                                                .color(c.text_muted),
                                        ),
                                ),
                        )
                        .child(status_badge),
                )
                .child(
                    text(reason_line.to_string())
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap()
                        .min_w(0.0),
                );

            grid_row = grid_row.child(card);
        }
        rows = rows.child(grid_row);
    }

    section_card(
        k,
        "agent-settings-card",
        "Coding Agent",
        "CLI agent used for local reviews and local follow-ups.",
        rows,
    )
}

fn model_provider(m: &ModelOption) -> Option<String> {
    if let Some(p) = m
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        return Some(p.to_string());
    }
    m.id.split_once('/')
        .map(|(prefix, _)| prefix.trim().to_string())
        .filter(|p| !p.is_empty())
}

fn model_display_label(m: &ModelOption, provider: Option<&str>) -> String {
    let base = if !m.label.trim().is_empty() {
        m.label.trim()
    } else {
        m.id.trim()
    };
    if let Some(p) = provider {
        let suffix = format!(" ({p})");
        if let Some(stripped) = base.strip_suffix(&suffix)
            && !stripped.trim().is_empty()
        {
            return stripped.trim().to_string();
        }
    }
    base.to_string()
}

fn model_picker_card(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let active_model_id = s
        .settings
        .model
        .as_deref()
        .filter(|id| !id.is_empty())
        .or_else(|| {
            let t = s.settings_model_edit.text.trim();
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        })
        .or_else(|| s.models.first().map(|m| m.id.as_str()))
        .unwrap_or("");

    let mut providers_set: BTreeSet<String> = BTreeSet::new();
    for m in &s.models {
        if let Some(p) = model_provider(m) {
            providers_set.insert(p);
        }
    }
    let mut providers: Vec<String> = providers_set.into_iter().take(8).collect();
    if let Some(active_prov) = s.settings_model_provider_filter.as_ref()
        && !providers.iter().any(|p| p == active_prov)
    {
        providers.push(active_prov.clone());
    }

    let query = s.settings_model_filter_edit.text.trim().to_lowercase();
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let active_provider = s.settings_model_provider_filter.as_deref();
    let has_filter = !tokens.is_empty() || active_provider.is_some();

    let filtered: Vec<(&ModelOption, Option<String>)> = s
        .models
        .iter()
        .filter_map(|m| {
            let prov = model_provider(m);
            if let Some(req_p) = active_provider
                && prov.as_deref() != Some(req_p)
            {
                return None;
            }
            if !tokens.is_empty() {
                let hay = format!(
                    "{} {} {}",
                    m.id.to_lowercase(),
                    m.label.to_lowercase(),
                    prov.as_deref().unwrap_or("").to_lowercase()
                );
                if !tokens.iter().all(|tok| hay.contains(tok)) {
                    return None;
                }
            }
            Some((m, prov))
        })
        .collect();

    let header_row = row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(8.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .min_w(0.0)
                .shrink()
                .child(
                    text(format!("Model ({})", s.settings.code_agent.label()))
                        .font(k.ty.body_medium)
                        .color(c.text_base),
                )
                .child(
                    Badge::new(if active_model_id.is_empty() {
                        "Default".to_string()
                    } else {
                        active_model_id.to_string()
                    })
                    .variant(BadgeVariant::Subtle)
                    .build(k),
                ),
        )
        .child(
            Button::new("Refresh Models")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .icon(&icons::REFRESH)
                .on_press(|s: &mut AppState| {
                    let active = s.settings.code_agent;
                    s.models_loading = true;
                    s.spawn_bg(move |tx, waker| {
                        let agents = list_agent_availability();
                        let models = list_available_models_refresh(active);
                        let _ = tx.send(BackgroundMsg::AgentStatusRefreshed { agents, models });
                        if let Some(w) = waker {
                            w();
                        }
                    });
                })
                .build(k)
                .key("refresh-agent-status-btn"),
        );

    let filter_input = TextInput::new(&s.settings_model_filter_edit)
        .label("Filter models")
        .placeholder("Filter models by name or provider...")
        .leading_icon(k.glyph.search)
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.settings_model_filter_edit)
        .on_action(|s: &mut AppState, _| {
            s.settings_model_filter_edit = TextEdit::new("");
        })
        .build(k)
        .key("settings-model-filter-input");

    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(header_row)
        .child(filter_input);

    if providers.len() >= 2 {
        let mut prov_row = row().w_full().gap(6.0).flex_wrap().center_y();
        let all_active = s.settings_model_provider_filter.is_none();
        prov_row = prov_row.child(provider_pill(k, "All", None, all_active));
        for p in providers {
            let is_active = s.settings_model_provider_filter.as_deref() == Some(p.as_str());
            prov_row = prov_row.child(provider_pill(k, &p, Some(p.clone()), is_active));
        }
        body = body.child(prov_row);
    }

    let list_container = if s.models.is_empty() {
        row()
            .key("settings-model-list")
            .w_full()
            .h(96.0)
            .radius(k.radius.sm)
            .fill(c.bg_base)
            .border(1.0, c.border_weak)
            .center()
            .child(
                text("No models detected for this agent. Default CLI parameters will be used.")
                    .font(k.ty.small)
                    .color(c.text_faint),
            )
    } else if filtered.is_empty() {
        col()
            .key("settings-model-list")
            .w_full()
            .h(120.0)
            .gap(8.0)
            .radius(k.radius.sm)
            .fill(c.bg_base)
            .border(1.0, c.border_weak)
            .center()
            .child(
                text("No models match your filter.")
                    .font(k.ty.small)
                    .color(c.text_muted),
            )
            .child(
                Button::new("Clear filter")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| {
                        s.settings_model_filter_edit = TextEdit::new("");
                        s.settings_model_provider_filter = None;
                    })
                    .build(k),
            )
    } else {
        let mut list_rows = col().w_full().padding(4.0).gap(2.0);
        for (m, prov) in &filtered {
            let model_id = m.id.clone();
            let active = active_model_id == model_id;
            let display_label = model_display_label(m, prov.as_deref());

            let mut left = row().gap(8.0).center_y().grow(1.0).min_w(0.0);
            if active {
                left = left.child(icon(&icons::CHECK, 13.0).color(c.text_accent));
            } else {
                left = left.child(row().w(13.0));
            }
            left = left.child(
                text(display_label.clone())
                    .font(if active { k.ty.ui_medium } else { k.ty.ui })
                    .color(if active { c.text_base } else { c.text_muted })
                    .truncate()
                    .min_w(0.0),
            );

            let mut right = row().gap(8.0).center_y().shrink();
            if let Some(p) = prov {
                right = right.child(Badge::new(p).variant(BadgeVariant::Subtle).build(k));
            }
            if m.id != display_label {
                right = right.child(
                    text(m.id.clone())
                        .font(mono_small(k))
                        .color(c.text_faint)
                        .truncate(),
                );
            }

            let row_el = row()
                .key(format!("model-row-{}", m.id))
                .role("button")
                .label(&display_label)
                .w_full()
                .h(34.0)
                .px(10.0)
                .gap(8.0)
                .radius(k.radius.sm)
                .center_y()
                .justify_between()
                .fill(if active { c.layer_02 } else { Color::TRANSPARENT })
                .border(
                    1.0,
                    if active {
                        c.border_focus
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(c.hover)
                .on_press(move |s: &mut AppState| {
                    s.select_model(&model_id);
                })
                .child(left)
                .child(right);

            list_rows = list_rows.child(row_el);
        }

        let box_height = (filtered.len() as f32 * 36.0 + 10.0).clamp(112.0, 260.0);
        row()
            .w_full()
            .radius(k.radius.sm)
            .fill(c.bg_base)
            .border(1.0, c.border_weak)
            .child(
                scroll_y(list_rows)
                    .key("settings-model-list")
                    .w_full()
                    .h(box_height)
                    .min_h(0.0),
            )
    };

    let footer = row()
        .w_full()
        .center_y()
        .justify_between()
        .child(
            text(format!(
                "Showing {} of {} models",
                filtered.len(),
                s.models.len()
            ))
            .font(k.ty.small)
            .color(c.text_faint),
        )
        .children(has_filter.then(|| {
            Button::new("Clear filter")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    s.settings_model_filter_edit = TextEdit::new("");
                    s.settings_model_provider_filter = None;
                })
                .build(k)
                .key("settings-model-clear-filter")
        }));

    body = body.child(list_container).child(footer);

    col()
        .key("model-picker-card")
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_weak)
        .child(body)
}

fn provider_pill(k: &Kit, label: &str, target: Option<String>, active: bool) -> El {
    let c = &k.c;
    row()
        .key(format!("model-provider-{label}"))
        .role("button")
        .label(label)
        .h(24.0)
        .px(9.0)
        .radius(12.0)
        .center()
        .fill(if active { c.layer_03 } else { c.bg_base })
        .border(
            1.0,
            if active {
                c.border_focus
            } else {
                c.border_weak
            },
        )
        .hover(c.hover)
        .on_press(move |s: &mut AppState| {
            s.settings_model_provider_filter = if target.as_ref() == s.settings_model_provider_filter.as_ref() {
                None
            } else {
                target.clone()
            };
        })
        .child(
            text(label.to_string())
                .font(k.ty.small_medium)
                .color(if active { c.text_base } else { c.text_muted }),
        )
}

fn advanced_worktrees_card(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let worktree_toggle_row = row()
        .w_full()
        .padding(10.0)
        .radius(k.radius.sm)
        .fill(c.bg_base)
        .border(1.0, c.border_weak)
        .center_y()
        .justify_between()
        .gap(12.0)
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text("Enable read-only worktree access")
                        .font(k.ty.ui_medium)
                        .color(c.text_base),
                )
                .child(
                    text("Mount an isolated detached git worktree at the PR's HEAD commit.")
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                ),
        )
        .child(
            Switch::new(s.settings.enable_local_codebase)
                .label("Enable read-only worktree access")
                .hide_label()
                .on_toggle(|s: &mut AppState| {
                    s.settings.enable_local_codebase = !s.settings.enable_local_codebase;
                    save_app_settings_async(s.settings.clone());
                })
                .build(k)
                .key("settings-enable-worktree-switch"),
        );

    let auto_clone_toggle_row = row()
        .w_full()
        .padding(10.0)
        .radius(k.radius.sm)
        .fill(c.bg_base)
        .border(1.0, c.border_weak)
        .center_y()
        .justify_between()
        .gap(12.0)
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text("Auto-clone missing repositories")
                        .font(k.ty.ui_medium)
                        .color(c.text_base),
                )
                .child(
                    text("Maintain a blobless bare cache in ~/.cache/reviewer-agent/repos.")
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                ),
        )
        .child(
            Switch::new(s.settings.auto_clone_repos)
                .label("Auto-clone missing repositories")
                .hide_label()
                .disabled(!s.settings.enable_local_codebase)
                .on_toggle(|s: &mut AppState| {
                    s.settings.auto_clone_repos = !s.settings.auto_clone_repos;
                    save_app_settings_async(s.settings.clone());
                })
                .build(k)
                .key("settings-auto-clone-switch"),
        );

    let mut roots_list = col().w_full().gap(6.0);
    if s.settings.local_repo_roots.is_empty() {
        roots_list = roots_list.child(
            text("Auto-scanning ~/Projects, ~/Code, ~/dev, ~/src, ~/workspace, and ~/repos.")
                .font(k.ty.small)
                .color(c.text_muted)
                .wrap(),
        );
    } else {
        for (idx, root) in s.settings.local_repo_roots.iter().enumerate() {
            roots_list = roots_list.child(
                row()
                    .key(format!("local-root-{idx}"))
                    .w_full()
                    .px(10.0)
                    .py(6.0)
                    .radius(k.radius.sm)
                    .fill(c.bg_base)
                    .border(1.0, c.border_weak)
                    .center_y()
                    .justify_between()
                    .gap(8.0)
                    .child(
                        row()
                            .gap(8.0)
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .center_y()
                            .child(icon(&icons::FOLDER, 14.0).color(c.icon_muted))
                            .child(
                                text(root.clone())
                                    .font(mono_small(k))
                                    .color(c.text_base)
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .truncate(),
                            ),
                    )
                    .child(
                        IconButton::new(&icons::TRASH)
                            .variant(IconButtonVariant::GhostMuted)
                            .control_size(ControlSize::Small)
                            .help("Remove folder")
                            .on_press(move |s: &mut AppState| {
                                if idx < s.settings.local_repo_roots.len() {
                                    s.settings.local_repo_roots.remove(idx);
                                    save_app_settings_async(s.settings.clone());
                                }
                            })
                            .build(k)
                            .key(format!("remove-local-root-{idx}")),
                    ),
            );
        }
    }

    let add_root_btn = Button::new("Add Folder...")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .icon(&icons::PLUS)
        .on_press_tx(|_s: &mut AppState, tx: &mut Tx| {
            let options = FileDialogOptions {
                title: "Select Local Repositories Folder".into(),
                ..Default::default()
            };
            tx.open_folder(options, |s: &mut AppState, result, tx| match result {
                Ok(Some(path)) => {
                    let chosen = path.to_string_lossy().trim().to_string();
                    if !chosen.is_empty()
                        && !s.settings.local_repo_roots.iter().any(|r| r == &chosen)
                    {
                        s.settings.local_repo_roots.push(chosen);
                        save_app_settings_async(s.settings.clone());
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    s.push_toast(
                        Tone::Error,
                        "Failed to open folder picker",
                        Some(err.to_string()),
                        tx,
                    );
                }
            });
        })
        .build(k)
        .key("settings-add-repo-root");

    section_card(
        k,
        "local-codebase-card",
        "Local Codebase Access (Worktrees)",
        "Let the local agent inspect full files and callers inside a temporary worktree.",
        col()
            .w_full()
            .gap(10.0)
            .child(worktree_toggle_row)
            .child(auto_clone_toggle_row)
            .child(
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        row()
                            .w_full()
                            .center_y()
                            .justify_between()
                            .child(
                                text("Local Repository Folders")
                                    .font(k.ty.ui_medium)
                                    .color(c.text_base),
                            )
                            .child(add_root_btn),
                    )
                    .child(roots_list),
            ),
    )
}

fn advanced_export_card(s: &AppState, k: &Kit) -> El {
    let export_dir_input = TextInput::new(&s.settings_export_dir_edit)
        .label("Markdown Export Directory")
        .placeholder("~/Downloads (default when empty)")
        .leading_icon(&icons::FOLDER)
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.settings_export_dir_edit)
        .on_action(|s: &mut AppState, _| {
            s.settings_export_dir_edit = TextEdit::new("");
        })
        .build(k)
        .key("settings-export-dir-input");

    let browse_dir_btn = Button::new("Browse...")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Regular)
        .icon(&icons::FOLDER)
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
            let cur = s.settings_export_dir_edit.text.trim();
            let dir = (!cur.is_empty()).then(|| std::path::PathBuf::from(cur));
            let options = FileDialogOptions {
                title: "Select Review Export Folder".into(),
                directory: dir,
                ..Default::default()
            };
            tx.open_folder(options, |s: &mut AppState, result, tx| match result {
                Ok(Some(path)) => {
                    s.settings_export_dir_edit = TextEdit::new(path.to_string_lossy().as_ref());
                }
                Ok(None) => {}
                Err(err) => {
                    s.push_toast(
                        Tone::Error,
                        "Failed to open folder picker",
                        Some(err.to_string()),
                        tx,
                    );
                }
            });
        })
        .build(k)
        .key("settings-export-dir-browse");

    section_card(
        k,
        "preferences-card",
        "Markdown Export Folder",
        "Default destination when exporting reviews as Markdown (.md).",
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(export_dir_input.grow(1.0).min_w(0.0))
            .child(browse_dir_btn),
    )
}

fn advanced_instructions_card(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let mut inst_list = col().w_full().gap(8.0);
    for (idx, inst) in s.settings.custom_instructions.iter().enumerate() {
        let preview = inst
            .content
            .lines()
            .find(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
            .unwrap_or("Custom reviewer rule")
            .to_string();

        let row_el = row()
            .key(format!("inst-row-{idx}"))
            .w_full()
            .padding(10.0)
            .radius(k.radius.sm)
            .fill(c.bg_base)
            .border(1.0, c.border_weak)
            .center_y()
            .justify_between()
            .gap(8.0)
            .child(
                col()
                    .gap(2.0)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .child(
                        text(inst.name.clone())
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    )
                    .child(
                        text(preview)
                            .font(k.ty.small)
                            .color(c.text_muted)
                            .truncate(),
                    ),
            )
            .child(
                row()
                    .gap(4.0)
                    .center_y()
                    .child(
                        Button::new("Edit")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(move |s: &mut AppState| {
                                if let Some(item) = s.settings.custom_instructions.get(idx) {
                                    s.instruction_name_edit = TextEdit::new(item.name.clone());
                                    s.instruction_body_edit = TextEdit::new(item.content.clone());
                                    s.instruction_editor_read_mode = false;
                                    s.modal = ActiveModal::InstructionEditor { index: Some(idx) };
                                }
                            })
                            .build(k)
                            .key(format!("edit-inst-{idx}")),
                    )
                    .children(if s.settings.custom_instructions.len() > 1 {
                        Some(
                            IconButton::new(&icons::TRASH)
                                .variant(IconButtonVariant::GhostMuted)
                                .control_size(ControlSize::Small)
                                .help("Remove instruction")
                                .on_press(move |s: &mut AppState| {
                                    if idx < s.settings.custom_instructions.len() {
                                        s.settings.custom_instructions.remove(idx);
                                        s.sync_selected_instruction();
                                        save_app_settings_async(s.settings.clone());
                                        s.sync_remote_preferences();
                                    }
                                })
                                .build(k)
                                .key(format!("del-inst-{idx}")),
                        )
                    } else {
                        None
                    }),
            );
        inst_list = inst_list.child(row_el);
    }

    section_card(
        k,
        "instructions-card",
        "Custom Reviewer Instructions",
        "Stored in ~/.config/reviewer-agent/reviewer-instructions.json.",
        col()
            .w_full()
            .gap(10.0)
            .child(inst_list)
            .child(
                row().child(
                    Button::new("Add Instruction Set")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .icon(&icons::PLUS)
                        .on_press(|s: &mut AppState| {
                            s.instruction_name_edit = TextEdit::new("Security & Correctness");
                            s.instruction_body_edit = TextEdit::new(
                                "- Check for authorization bypasses and unvalidated inputs.\n- Verify error propagation and resource cleanup.",
                            );
                            s.instruction_editor_read_mode = false;
                            s.modal = ActiveModal::InstructionEditor { index: None };
                        })
                        .build(k)
                        .key("add-instruction-btn"),
                ),
            ),
    )
}

fn advanced_cache_card(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    section_card(
        k,
        "storage-auth-card",
        "Local Cache",
        "Cached pull requests, diffs, generated reviews, and worktrees.",
        row()
            .w_full()
            .padding(10.0)
            .radius(k.radius.sm)
            .fill(c.bg_base)
            .border(1.0, c.border_weak)
            .center_y()
            .justify_between()
            .child(
                col()
                    .gap(2.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .child(
                        text("Cached PRs & Reviews")
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    )
                    .child(
                        text(format!(
                            "{} PRs · {} diffs · {} reviews · {} repos · {} worktrees",
                            s.cache_stats.pull_request_details,
                            s.cache_stats.pull_request_diffs,
                            s.cache_stats.generated_reviews,
                            s.cache_stats.cached_repos,
                            s.cache_stats.cached_worktrees
                        ))
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                    ),
            )
            .child(
                Button::new("Clear Cache")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .icon(&icons::TRASH)
                    .on_press(|s: &mut AppState| {
                        s.modal = ActiveModal::ConfirmClearCache;
                    })
                    .build(k)
                    .key("settings-clear-cache"),
            ),
    )
}

fn section_card(k: &Kit, key: &str, title: &str, subtitle: &str, body: El) -> El {
    let c = &k.c;
    col()
        .key(key)
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_weak)
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(title.to_string())
                        .font(k.ty.body_medium)
                        .color(c.text_base)
                        .wrap(),
                )
                .child(
                    text(subtitle.to_string())
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                ),
        )
        .child(body)
}

fn remote_card(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let enabled = s.settings.remote_enabled;
    let configured = s.is_remote_configured();

    let gh_status = if s.auth.authenticated {
        format!(
            "Signed in as @{}",
            s.auth.username.as_deref().unwrap_or("user")
        )
    } else if !s.auth.cli_installed {
        "GitHub CLI (gh) not found".to_string()
    } else {
        "Sign in with GitHub CLI required".to_string()
    };

    let gh_status_row = row()
        .key("settings-local-status-row")
        .w_full()
        .padding(10.0)
        .radius(k.radius.sm)
        .fill(c.bg_base)
        .border(1.0, c.border_weak)
        .flex_wrap()
        .gap(8.0)
        .center_y()
        .justify_between()
        .child(
            row()
                .gap(8.0)
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .child(icon(&icons::GITHUB, 16.0).color(c.icon_base))
                .child(
                    text(gh_status)
                        .font(k.ty.ui_medium)
                        .color(c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    Button::new("Re-check")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| {
                            s.auth_loading = true;
                            s.spawn_bg(|tx, waker| {
                                let auth = check_auth_status_uncached();
                                let _ = tx.send(BackgroundMsg::AuthChecked(auth));
                                if let Some(w) = waker {
                                    w();
                                }
                            });
                        })
                        .build(k)
                        .key("settings-recheck-gh"),
                )
                .children((!s.auth.authenticated).then(|| {
                    Button::new("Sign in with GitHub")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| s.trigger_github_login())
                        .build(k)
                        .key("settings-gh-login")
                })),
        );

    let prereview_toggle_row = row()
        .w_full()
        .padding(10.0)
        .radius(k.radius.sm)
        .fill(c.bg_base)
        .border(1.0, c.border_weak)
        .center_y()
        .justify_between()
        .gap(12.0)
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text("Cloud Pre-Review (Triage)")
                        .font(k.ty.ui_medium)
                        .color(c.text_base),
                )
                .child(
                    text("Automatically pre-review incoming PRs on your server to feed deep local reviews.")
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                ),
        )
        .child(
            Switch::new(enabled)
                .label("Enable cloud pre-reviews")
                .hide_label()
                .on_toggle(|s: &mut AppState| {
                    s.set_remote_enabled(!s.settings.remote_enabled);
                })
                .build(k)
                .key("settings-cloud-prereview-switch"),
        );

    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(gh_status_row)
        .child(prereview_toggle_row);

    if enabled {
        let mut identity = row()
            .gap(8.0)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .center_y()
            .flex_wrap()
            .child(icon(&icons::SERVER, 16.0).color(c.icon_base))
            .child(remote_connection_pill(s, k));
        if let Some(login) = s.settings.remote_github_login.as_deref() {
            identity = identity.child(
                Badge::new(format!("@{login}"))
                    .variant(BadgeVariant::Subtle)
                    .build(k)
                    .key("settings-remote-login"),
            );
        }
        if let Some(me) = &s.remote_me {
            identity = identity.child(
                text(format!(
                    "{} PRs · {} ready",
                    me.tracked_pr_count, me.ready_review_count
                ))
                .font(k.ty.small)
                .color(c.text_muted)
                .key("settings-remote-stats"),
            );
        }

        let mut actions = row().gap(6.0).center_y().flex_wrap();
        if configured {
            actions = actions
                .child(
                    Button::new("Sync Now")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .icon(&icons::REFRESH)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.trigger_remote_sync(tx))
                        .build(k)
                        .key("settings-remote-sync-btn"),
                )
                .child(
                    Button::new("Disconnect")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.disconnect_remote(tx))
                        .build(k)
                        .key("settings-remote-disconnect-btn"),
                );
        } else if s.remote_auth_busy {
            actions = actions.child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .icon(k.glyph.close)
                    .on_press(|s: &mut AppState| s.cancel_remote_auth())
                    .build(k)
                    .key("settings-remote-cancel-auth"),
            );
        } else {
            actions = actions.child(
                Button::new("Sign in with GitHub")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Small)
                    .icon(&icons::GITHUB)
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                        s.trigger_remote_auto_connect(tx);
                    })
                    .build(k)
                    .key("settings-cloud-signin-btn"),
            );
        }

        let remote_status_row = row()
            .key("settings-remote-status-row")
            .w_full()
            .padding(10.0)
            .radius(k.radius.sm)
            .fill(c.bg_base)
            .border(1.0, c.border_weak)
            .flex_wrap()
            .gap(8.0)
            .center_y()
            .justify_between()
            .child(identity)
            .child(actions);

        body = body.child(remote_status_row);
        if let Some(msg) = remote_auth_messages(s, k, "settings-remote") {
            body = body.child(msg);
        }
    }

    section_card(
        k,
        "remote-server-card",
        "Account & Cloud Pre-Review",
        "GitHub account and optional background pre-review server for PR triage.",
        body,
    )
}

/// Small rounded label tinted with a semantic state colour.
pub fn tone_pill(k: &Kit, label: impl Into<String>, tone: &StateColors) -> El {
    let label = label.into();
    row()
        .label(label.clone())
        .h(20.0)
        .px(7.0)
        .radius(10.0)
        .center()
        .min_w(0.0)
        .shrink()
        .fill(tone.bg)
        .border(0.5, tone.border)
        .child(
            text(label)
                .font(k.ty.small_medium)
                .color(tone.fg)
                .truncate()
                .min_w(0.0),
        )
}

/// Cloud connection state pill.
pub fn remote_connection_pill(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    if s.remote_auth_busy {
        return tone_pill(k, "Signing in…", &c.info).key("remote-connection-pill");
    }
    let pill = match &s.remote_connection {
        RemoteConnectionState::Connected => tone_pill(k, "Connected", &c.success),
        RemoteConnectionState::Connecting => tone_pill(k, "Connecting…", &c.info),
        RemoteConnectionState::Error(_) => tone_pill(k, "Offline", &c.danger),
        RemoteConnectionState::Disconnected => {
            if !s.settings.remote_enabled {
                Badge::new("Local").variant(BadgeVariant::Subtle).build(k)
            } else {
                Badge::new("Sign in").variant(BadgeVariant::Subtle).build(k)
            }
        }
    };
    pill.key("remote-connection-pill")
}

/// Pre-review status of one PR on the cloud reviewer; `None` renders nothing.
pub fn remote_review_pill(k: &Kit, status: RemoteReviewStatus) -> Option<El> {
    let c = &k.c;
    let (label, tone) = match status {
        RemoteReviewStatus::Ready => ("AI Ready", &c.success),
        RemoteReviewStatus::Reviewing => ("Reviewing", &c.info),
        RemoteReviewStatus::Queued => ("Queued", &c.info),
        RemoteReviewStatus::Stale => ("Stale", &c.warning),
        RemoteReviewStatus::Failed => ("Failed", &c.danger),
        RemoteReviewStatus::None => return None,
    };
    Some(tone_pill(k, label, tone))
}

/// Status / error boxes for the cloud sign-in flow.
pub fn remote_auth_messages(s: &AppState, k: &Kit, key_prefix: &str) -> Option<El> {
    let c = &k.c;
    let mut out = col().w_full().gap(6.0);
    let mut any = false;
    if let Some(status) = &s.remote_auth_status {
        any = true;
        out = out.child(
            row()
                .key(format!("{key_prefix}-auth-status"))
                .w_full()
                .padding(10.0)
                .gap(8.0)
                .radius(k.radius.sm)
                .fill(c.info.bg)
                .border(1.0, c.info.border)
                .center_y()
                .child(icon(&icons::INFO, 14.0).color(c.info.fg))
                .child(
                    text(status.clone())
                        .font(k.ty.small)
                        .color(c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }
    let conn_err = match &s.remote_connection {
        RemoteConnectionState::Error(e) => Some(e.as_str()),
        _ => None,
    };
    if let Some(err) = s.remote_auth_error.as_deref().or(conn_err) {
        any = true;
        out = out.child(
            row()
                .key(format!("{key_prefix}-auth-error"))
                .w_full()
                .padding(10.0)
                .gap(8.0)
                .radius(k.radius.sm)
                .fill(c.danger.bg)
                .border(1.0, c.danger.border)
                .center_y()
                .child(icon(&icons::WARNING, 14.0).color(c.danger.fg))
                .child(
                    text(err.to_string())
                        .font(k.ty.small)
                        .color(c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }
    any.then_some(out)
}
