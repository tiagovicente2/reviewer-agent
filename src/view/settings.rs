use rune::{col, icon, row, text, El, FileDialogOptions, TextEdit, Tx};
use rune_kit::shell::Page;
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    SegmentedControl, StateColors, Switch, TextInput,
};
use rune_theme_opencode::icons;

use crate::agent::{list_agent_availability, list_available_models_refresh};
use crate::github::check_auth_status_uncached;
use crate::model::{
    CodeAgent, ColorMode, RemoteConnectionState, RemoteReviewStatus, ReviewLanguage, Tone,
};
use crate::state::{ActiveModal, AppState, BackgroundMsg, Screen};
use crate::storage::save_app_settings_async;
use crate::view::{mono_small, scroll_y};

pub fn view(s: &AppState, k: &Kit, inset: f32, _layer: &mut Vec<El>) -> El {
    let c = &k.c;
    let dirty = s.is_settings_dirty();

    let back = Button::new("Back to Workspace")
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
            Button::new("Setup Wizard")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .icon(&icons::REVIEW)
                .on_press(|s: &mut AppState| {
                    s.open_onboarding();
                })
                .build(k)
                .key("settings-open-onboarding-btn"),
        )
        .child(
            text(if dirty {
                "Unsaved settings changes"
            } else {
                "All changes saved"
            })
            .font(k.ty.small)
            .color(if dirty { c.warning.fg } else { c.text_faint }),
        )
        .child(save_btn);

    // 1. Appearance Section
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

    let appearance_card = section_card(
        k,
        "appearance-card",
        "Appearance",
        "Choose how Reviewer Agent adapts to your desktop color theme.",
        row()
            .w_full()
            .center_y()
            .justify_between()
            .child(
                text("Theme Mode")
                    .font(k.ty.ui_medium)
                    .color(c.text_base),
            )
            .child(color_seg),
    );

    // 2. Coding Agent & Model Section
    let mut agent_grid = col().w_full().gap(8.0);
    for agent in CodeAgent::ALL {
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

        let agent_row = row()
            .key(format!("agent-card-{}", agent.as_str()))
            .role("button")
            .label(agent.label())
            .w_full()
            .padding(12.0)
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
            .center_y()
            .justify_between()
            .on_press(move |s: &mut AppState| {
                s.select_code_agent(agent);
            })
            .child(
                col()
                    .gap(2.0)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(
                                text(agent.label())
                                    .font(k.ty.ui_medium)
                                    .color(c.text_base),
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
                    .child(
                        text(reason_line.to_string())
                            .font(k.ty.small)
                            .color(c.text_muted)
                            .wrap(),
                    ),
            )
            .child(status_badge);

        agent_grid = agent_grid.child(agent_row);
    }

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

    let mut model_chips = row().w_full().gap(8.0).flex_wrap().center_y();
    for m in &s.models {
        let model_id = m.id.clone();
        let active = active_model_id == model_id;
        let display_label = if !m.label.is_empty() && m.label != m.id {
            m.label.clone()
        } else {
            m.id.clone()
        };

        let mut chip = row()
            .key(format!("model-chip-{model_id}"))
            .role("button")
            .label(&display_label)
            .h(32.0)
            .px(12.0)
            .gap(6.0)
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
                s.select_model(&model_id);
            });

        if active {
            chip = chip.child(icon(&icons::CHECK, 13.0).color(c.text_accent));
        }

        chip = chip.child(
            text(display_label)
                .font(if active { k.ty.small_medium } else { k.ty.small })
                .color(if active { c.text_base } else { c.text_muted }),
        );

        model_chips = model_chips.child(chip);
    }

    let model_header = row()
        .w_full()
        .center_y()
        .justify_between()
        .child(
            col()
                .gap(2.0)
                .child(
                    text(format!("Model ({})", s.settings.code_agent.label()))
                        .font(k.ty.ui_medium)
                        .color(c.text_base),
                )
                .child(
                    text(if active_model_id.is_empty() {
                        "Using agent default model".to_string()
                    } else {
                        format!("Active: {active_model_id}")
                    })
                    .font(k.ty.small)
                    .color(c.text_muted),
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
                        let _ = tx.send(BackgroundMsg::AgentStatusRefreshed {
                            agents,
                            models,
                        });
                        if let Some(w) = waker {
                            w();
                        }
                    });
                })
                .build(k)
                .key("refresh-agent-status-btn"),
        );

    let agent_card = section_card(
        k,
        "agent-settings-card",
        "Coding Agent & Model",
        "Select the local CLI agent used to analyze pull requests and stream structured NDJSON findings.",
        col()
            .w_full()
            .gap(14.0)
            .child(agent_grid)
            .child(
                col()
                    .w_full()
                    .gap(10.0)
                    .child(model_header)
                    .child(if s.models.is_empty() {
                        col().child(
                            text("No models detected for this agent. Default CLI parameters will be used.")
                                .font(k.ty.small)
                                .color(c.text_faint),
                        )
                    } else {
                        col().child(model_chips)
                    }),
            ),
    );

    // 3. Local Codebase Access (Git Worktrees)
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
                    text("Mount an isolated detached git worktree at the PR's HEAD commit so the agent can read full files, callers, and tests without touching your local branches.")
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
                    text("Lazily maintain a blobless bare cache in ~/.cache/reviewer-agent/repos when a PR's repository is not cloned locally.")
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
            text("Auto-scanning ~/Projects, ~/Code, ~/dev, ~/src, ~/workspace, and ~/repos. Add custom folders below to override.")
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

    let local_codebase_card = section_card(
        k,
        "local-codebase-card",
        "Local Codebase Access (Worktrees)",
        "Let the AI reviewer explore full files, callers, and tests inside a temporary detached worktree at the PR's HEAD commit.",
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
    );

    // 4. Review Language & Export Directory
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
                })
                .child(
                    text(format!("{} ({})", lang.label(), lang.as_str()))
                        .font(k.ty.ui)
                        .color(if active { c.text_base } else { c.text_muted }),
                ),
        );
    }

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

    let preferences_card = section_card(
        k,
        "preferences-card",
        "Review Language & Export",
        "Configure the human-readable output language and default folder for exported Markdown (.md) reviews.",
        col()
            .w_full()
            .gap(12.0)
            .child(
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        text("Review Output Language")
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    )
                    .child(lang_row),
            )
            .child(
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        text("Markdown Export Folder")
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(export_dir_input.grow(1.0).min_w(0.0))
                            .child(browse_dir_btn),
                    ),
            ),
    );

    // 4. Custom Reviewer Instructions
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

    let instructions_card = section_card(
        k,
        "instructions-card",
        "Custom Reviewer Instructions",
        "Stored in ~/.config/reviewer-agent/reviewer-instructions.json and appended to the AI system prompt.",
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
                            s.modal = ActiveModal::InstructionEditor { index: None };
                        })
                        .build(k)
                        .key("add-instruction-btn"),
                ),
            ),
    );

    // 5. GitHub CLI & Local Cache Card
    let gh_status_text = if s.auth.authenticated {
        format!(
            "Authenticated as @{}",
            s.auth.username.as_deref().unwrap_or("user")
        )
    } else if !s.auth.cli_installed {
        "GitHub CLI (gh) not found in PATH".to_string()
    } else {
        s.auth
            .error
            .clone()
            .unwrap_or_else(|| "Not signed in to GitHub CLI".to_string())
    };

    let storage_card = section_card(
        k,
        "storage-auth-card",
        "GitHub CLI & Local Cache",
        "Manage GitHub authentication and local PR diff / review caches.",
        col()
            .w_full()
            .gap(12.0)
            .child(
                row()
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
                            .shrink()
                            .min_w(0.0)
                            .center_y()
                            .child(icon(&icons::GITHUB, 16.0).color(c.icon_base))
                            .child(
                                text(gh_status_text)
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
                            .children(if !s.auth.authenticated {
                                Some(
                                    Button::new("Sign in with GitHub")
                                        .variant(ButtonVariant::Submit)
                                        .control_size(ControlSize::Small)
                                        .on_press(|s: &mut AppState| s.trigger_github_login())
                                        .build(k)
                                        .key("settings-gh-login"),
                                )
                            } else {
                                None
                            }),
                    ),
            )
            .child(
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
                                text("Cached PRs & Generated Reviews")
                                    .font(k.ty.ui_medium)
                                    .color(c.text_base),
                            )
                            .child(
                                text(format!(
                                    "{} PR details · {} diffs · {} saved AI reviews · {} cached repos · {} worktrees",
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
            ),
    );

    let body = scroll_y(
        col()
            .key("settings-scroll-inner")
            .w_full()
            .padding(24.0)
            .items_center()
            .child(
                col()
                    .w_full()
                    .max_w(720.0)
                    .gap(16.0)
                    .child(appearance_card)
                    .child(remote_card(s, k))
                    .child(agent_card)
                    .child(local_codebase_card)
                    .child(preferences_card)
                    .child(instructions_card)
                    .child(storage_card),
            ),
    )
    .key("settings-scroll")
    .w_full()
    .h_full()
    .min_h(0.0);

    Page::new(body)
        .title("Settings")
        .leading(back)
        .trailing(trailing)
        .titlebar_inset(inset)
        .frame_inset(8.0)
        .toolbar_in_panel()
        .build(k)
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
                .child(text(title.to_string()).font(k.ty.body_medium).color(c.text_base).wrap())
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
    let has_session = s.settings.remote_session_token.is_some();

    let toggle_row = row()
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
                    text("Use remote pre-reviewer server")
                        .font(k.ty.ui_medium)
                        .color(c.text_base),
                )
                .child(
                    text("The server watches your review requests and pre-reviews new commits. Publishing to GitHub always stays local.")
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                ),
        )
        .child(
            Switch::new(enabled)
                .label("Use remote pre-reviewer server")
                .hide_label()
                .on_toggle(|s: &mut AppState| s.set_remote_enabled(!s.settings.remote_enabled))
                .build(k)
                .key("settings-remote-enabled-switch"),
        );

    let url_input = TextInput::new(&s.remote_server_url_edit)
        .label("Remote server URL")
        .placeholder("https://reviewer.arpgg.io")
        .leading_icon(&icons::SERVER)
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.remote_server_url_edit)
        .on_submit(|s: &mut AppState, _| s.trigger_remote_health_check())
        .build(k)
        .key("settings-remote-url-input");

    let url_row = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(url_input.grow(1.0).min_w(0.0))
        .child(
            Button::new("Test")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .icon(&icons::REFRESH)
                .on_press(|s: &mut AppState| s.trigger_remote_health_check())
                .build(k)
                .key("settings-remote-test-btn"),
        );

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
                "{} tracked PRs · {} ready reviews",
                me.tracked_pr_count, me.ready_review_count
            ))
            .font(k.ty.small)
            .color(c.text_muted)
            .key("settings-remote-stats"),
        );
    } else if let Some(health) = &s.remote_health
        && !health.version.is_empty()
    {
        identity = identity.child(
            text(format!("Server v{}", health.version))
                .font(k.ty.small)
                .color(c.text_muted),
        );
    }

    let oauth_available = s
        .remote_health
        .as_ref()
        .map(|h| h.oauth_configured)
        .unwrap_or(false);
    let oauth_explicitly_off = s
        .remote_health
        .as_ref()
        .is_some_and(|h| !h.oauth_configured);

    let mut actions = row().gap(6.0).center_y().flex_wrap();
    if configured {
        actions = actions.child(
            Button::new("Sync Now")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .icon(&icons::REFRESH)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.trigger_remote_sync(tx))
                .build(k)
                .key("settings-remote-sync-btn"),
        );
    }
    if s.remote_auth_busy {
        actions = actions.child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .icon(k.glyph.close)
                .on_press(|s: &mut AppState| s.cancel_remote_auth())
                .build(k)
                .key("settings-remote-cancel-auth"),
        );
    } else if !configured {
        if oauth_available {
            actions = actions
                .child(
                    Button::new("GitHub OAuth")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .icon(&icons::GITHUB)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                            s.trigger_remote_oauth_login(tx)
                        })
                        .build(k)
                        .key("settings-remote-oauth-btn"),
                )
                .child(
                    Button::new("Connect via local gh")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .disabled(!s.auth.authenticated)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                            s.trigger_remote_connect_with_gh(tx)
                        })
                        .build(k)
                        .key("settings-remote-gh-btn"),
                );
        } else {
            actions = actions
                .child(
                    Button::new("Connect via local gh")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .icon(&icons::GITHUB)
                        .disabled(!s.auth.authenticated)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                            s.trigger_remote_connect_with_gh(tx)
                        })
                        .build(k)
                        .key("settings-remote-gh-btn"),
                )
                .child(
                    Button::new("GitHub OAuth")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .disabled(oauth_explicitly_off)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                            s.trigger_remote_oauth_login(tx)
                        })
                        .build(k)
                        .key("settings-remote-oauth-btn"),
                );
        }
    }
    if has_session {
        actions = actions.child(
            Button::new("Disconnect")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.disconnect_remote(tx))
                .build(k)
                .key("settings-remote-disconnect-btn"),
        );
    }

    let status_row = row()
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

    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(toggle_row)
        .child(url_row)
        .child(status_row);
    if oauth_explicitly_off && !configured {
        body = body.child(
            text("Browser OAuth is not configured on this server — use Connect via local gh.")
                .font(k.ty.small)
                .color(c.text_muted)
                .wrap(),
        );
    }
    if let Some(msg) = remote_auth_messages(s, k, "settings-remote") {
        body = body.child(msg);
    }

    section_card(
        k,
        "remote-server-card",
        "Remote Pre-Reviewer Server (Coolify)",
        "Connect a self-hosted reviewer so PRs arrive already reviewed. Leave it off to stay fully local.",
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

/// Remote server state: busy sign-in, connection, or the last health check.
pub fn remote_connection_pill(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    if s.remote_auth_busy {
        return tone_pill(k, "Signing in…", &c.info).key("remote-connection-pill");
    }
    let pill = match &s.remote_connection {
        RemoteConnectionState::Connected => tone_pill(k, "Connected", &c.success),
        RemoteConnectionState::Connecting => tone_pill(k, "Connecting…", &c.info),
        RemoteConnectionState::Error(_) => tone_pill(k, "Connection error", &c.danger),
        RemoteConnectionState::Disconnected => match &s.remote_health {
            Some(h) if h.oauth_configured => tone_pill(k, "OAuth ready", &c.success),
            Some(_) => tone_pill(k, "Reachable · OAuth off", &c.warning),
            None if !s.settings.remote_enabled => {
                Badge::new("Local-only").variant(BadgeVariant::Subtle).build(k)
            }
            None => Badge::new("Not checked").variant(BadgeVariant::Subtle).build(k),
        },
    };
    pill.key("remote-connection-pill")
}

/// Pre-review status of one PR on the remote server; `None` renders nothing.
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

/// Status / error boxes for the remote sign-in flow.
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
