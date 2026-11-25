use rune::{col, icon, row, text, El, Tx};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Kit, SegmentedControl, TextInput,
};
use rune_theme_opencode::icons;

use crate::github::check_auth_status_uncached;
use crate::model::{CodeAgent, ColorMode, ReviewLanguage, Tone};
use crate::state::{AppState, BackgroundMsg, Screen};
use crate::storage::save_app_settings_async;
use crate::view::settings::{remote_auth_messages, remote_connection_pill};
use crate::view::{mono_small, scroll_y};

pub fn view(s: &AppState, k: &Kit) -> El {
    let c = &k.c;

    let step_labels = ["1. GitHub & Server", "2. Coding Agent", "3. Preferences"];
    let step_seg = SegmentedControl::new(&step_labels, Some(s.onboarding_step.min(2)))
        .label("Onboarding progress")
        .width(None)
        .on_pick(|s: &mut AppState, idx, _| {
            s.onboarding_step = idx;
        })
        .build(k)
        .key("onboarding-steps");

    let step_body = match s.onboarding_step {
        0 => render_github_step(s, k),
        1 => render_agent_step(s, k),
        _ => render_preferences_step(s, k),
    };

    let nav_row = row()
        .w_full()
        .pt(12.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], c.border_weak)
        .center_y()
        .justify_between()
        .child(if s.onboarding_step > 0 {
            Button::new("Previous")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut AppState| {
                    s.onboarding_step = s.onboarding_step.saturating_sub(1);
                })
                .build(k)
                .key("onboarding-prev")
        } else {
            Button::new("Skip Setup")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    finish_onboarding(s, tx);
                })
                .build(k)
                .key("onboarding-skip")
        })
        .child(if s.onboarding_step < 2 {
            Button::new("Continue")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut AppState| {
                    s.onboarding_step = (s.onboarding_step + 1).min(2);
                })
                .build(k)
                .key("onboarding-next")
        } else {
            Button::new("Enter Workspace")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Regular)
                .icon(&icons::CHECK)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    finish_onboarding(s, tx);
                })
                .build(k)
                .key("onboarding-finish")
        });

    let wizard_card = col()
        .key("onboarding-card")
        .w_full()
        .max_w(640.0)
        .padding(24.0)
        .gap(16.0)
        .radius(k.radius.lg)
        .fill(c.layer_01)
        .border(1.0, c.border_base)
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(icon(&icons::REVIEW, 22.0).color(c.text_accent))
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(
                            text("Welcome to Reviewer Agent")
                                .font(k.ty.body_medium)
                                .color(c.text_base),
                        )
                        .child(
                            text("Pull request review workspace with optional Coolify pre-review server and local coding agents.")
                                .font(k.ty.small)
                                .color(c.text_muted)
                                .wrap(),
                        ),
                ),
        )
        .child(step_seg)
        .child(step_body)
        .child(nav_row);

    scroll_y(
        col()
            .key("onboarding-screen")
            .w_full()
            .min_h(620.0)
            .padding(24.0)
            .center()
            .child(wizard_card),
    )
    .key("onboarding-scroll")
    .w_full()
    .h_full()
    .min_h(0.0)
    .fill(c.page)
}

fn render_github_step(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let configured = s.is_remote_configured();
    let has_session = s.settings.remote_session_token.is_some();

    // 1. Remote Pre-Reviewer Server (Coolify) setup card
    let url_input = TextInput::new(&s.remote_server_url_edit)
        .label("Coolify Server URL")
        .placeholder("https://reviewer.example.com")
        .leading_icon(&icons::SERVER)
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.remote_server_url_edit)
        .on_submit(|s: &mut AppState, _| s.trigger_remote_health_check())
        .build(k)
        .key("onboarding-remote-url-input");

    let mut remote_actions = row().w_full().gap(8.0).flex_wrap().center_y();
    if s.remote_auth_busy {
        remote_actions = remote_actions.child(
            Button::new("Cancel Sign-In")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .icon(k.glyph.close)
                .on_press(|s: &mut AppState| s.cancel_remote_auth())
                .build(k)
                .key("onboarding-remote-cancel-btn"),
        );
    } else if configured {
        remote_actions = remote_actions
            .child(
                Badge::new(format!(
                    "Connected as @{}",
                    s.settings.remote_github_login.as_deref().unwrap_or("user")
                ))
                .variant(BadgeVariant::Accent)
                .build(k)
                .key("onboarding-remote-connected-badge"),
            )
            .child(
                Button::new("Disconnect")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.disconnect_remote(tx))
                    .build(k)
                    .key("onboarding-remote-disconnect-btn"),
            );
    } else {
        remote_actions = remote_actions
            .child(
                Button::new("Sign in with GitHub (OAuth)")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Small)
                    .icon(&icons::GITHUB)
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.trigger_remote_oauth_login(tx))
                    .build(k)
                    .key("onboarding-remote-oauth-btn"),
            )
            .child(
                Button::new("Sign in with local `gh` & Share with Server")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .disabled(!s.auth.authenticated)
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                        s.trigger_remote_connect_with_gh(tx)
                    })
                    .build(k)
                    .key("onboarding-remote-gh-share-btn"),
            );
    }

    if !configured && !has_session {
        remote_actions = remote_actions.child(
            Button::new("Continue in Local-Only Mode")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    s.set_remote_enabled(false);
                    s.onboarding_step = 1;
                })
                .build(k)
                .key("onboarding-local-only-btn"),
        );
    }

    let mut remote_card = col()
        .key("onboarding-remote-card")
        .w_full()
        .padding(14.0)
        .gap(10.0)
        .radius(k.radius.md)
        .fill(c.bg_base)
        .border(1.0, c.border_weak)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .justify_between()
                .flex_wrap()
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(icon(&icons::SERVER, 16.0).color(c.text_accent))
                        .child(
                            text("Remote Pre-Reviewer Server (Coolify)")
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        ),
                )
                .child(remote_connection_pill(s, k)),
        )
        .child(
            text("Optional: pair with your self-hosted pre-reviewer so PRs arrive reviewed automatically. Everything stays private on your server; publishing to GitHub always happens locally.")
                .font(k.ty.small)
                .color(c.text_muted)
                .wrap(),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(url_input.grow(1.0).min_w(0.0))
                .child(
                    Button::new("Check Server")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Regular)
                        .icon(&icons::REFRESH)
                        .on_press(|s: &mut AppState| s.trigger_remote_health_check())
                        .build(k)
                        .key("onboarding-remote-check-btn"),
                ),
        )
        .child(remote_actions);

    if let Some(msgs) = remote_auth_messages(s, k, "onboarding-remote") {
        remote_card = remote_card.child(msgs);
    }

    // 2. Local GitHub CLI (`gh`) status card (used for local publishing + 1-click gh handoff)
    let status_badge = if s.auth.authenticated {
        Badge::new(format!(
            "Signed in as @{}",
            s.auth.username.as_deref().unwrap_or("user")
        ))
        .variant(BadgeVariant::Accent)
        .build(k)
    } else if !s.auth.cli_installed {
        Badge::new("gh CLI missing")
            .variant(BadgeVariant::Subtle)
            .build(k)
    } else {
        Badge::new("Authentication required")
            .variant(BadgeVariant::Neutral)
            .build(k)
    };

    let mut container = col()
        .key("onboarding-step-gh")
        .w_full()
        .gap(12.0)
        .child(remote_card)
        .child(
            col()
                .key("onboarding-local-gh-card")
                .w_full()
                .padding(14.0)
                .gap(10.0)
                .radius(k.radius.md)
                .fill(c.bg_base)
                .border(1.0, c.border_weak)
                .child(
                    row()
                        .w_full()
                        .flex_wrap()
                        .gap(8.0)
                        .center_y()
                        .justify_between()
                        .child(
                            row()
                                .gap(8.0)
                                .min_w(0.0)
                                .shrink()
                                .center_y()
                                .child(icon(&icons::GITHUB, 18.0).color(c.icon_base))
                                .child(
                                    text("Local GitHub CLI (`gh`)")
                                        .font(k.ty.ui_medium)
                                        .color(c.text_base),
                                )
                                .child(status_badge),
                        )
                        .child(
                            row()
                                .gap(6.0)
                                .center_y()
                                .child(
                                    Button::new(if s.auth_loading {
                                        "Checking..."
                                    } else {
                                        "Re-check"
                                    })
                                    .variant(ButtonVariant::Ghost)
                                    .control_size(ControlSize::Small)
                                    .disabled(s.auth_loading)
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
                                    .build(k),
                                )
                                .children(if !s.auth.authenticated {
                                    Some(
                                        Button::new(if s.auth_loading {
                                            "Signing in..."
                                        } else {
                                            "Sign in with Browser"
                                        })
                                        .variant(ButtonVariant::Submit)
                                        .control_size(ControlSize::Small)
                                        .disabled(s.auth_loading)
                                        .on_press(|s: &mut AppState| s.trigger_github_login())
                                        .build(k),
                                    )
                                } else {
                                    None
                                }),
                        ),
                )
                .child(
                    text("Used locally to publish inline comments, approve or request changes, and share your token with Coolify when org OAuth is restricted.")
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                ),
        );

    if let Some(err) = &s.auth.error {
        container = container.child(
            col()
                .key("onboarding-auth-error")
                .w_full()
                .padding(12.0)
                .gap(4.0)
                .radius(k.radius.sm)
                .fill(c.danger.bg)
                .border(1.0, c.danger.border)
                .child(
                    text("GitHub authentication issue")
                        .font(k.ty.small_medium)
                        .color(c.danger.fg),
                )
                .child(text(err.clone()).font(k.ty.small).color(c.text_base).wrap()),
        );
    }

    if !s.login_output.is_empty() {
        let joined = s.login_output.join("\n");
        let joined_copy = joined.clone();
        container = container.child(
            col()
                .key("onboarding-login-output")
                .w_full()
                .padding(12.0)
                .gap(8.0)
                .radius(k.radius.sm)
                .fill(c.layer_02)
                .border(1.0, c.border_weak)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .justify_between()
                        .child(
                            text("gh auth login output")
                                .font(k.ty.small_medium)
                                .color(c.text_muted),
                        )
                        .child(
                            Button::new("Copy Output")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                                    tx.copy(joined_copy.clone());
                                    s.push_toast(Tone::Info, "Copied login output", None, tx);
                                })
                                .build(k),
                        ),
                )
                .child(
                    text(joined)
                        .font(mono_small(k))
                        .color(c.text_base)
                        .wrap(),
                ),
        );
    }

    container
}

fn render_agent_step(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let mut list = col().w_full().gap(8.0);
    for agent in CodeAgent::ALL {
        let selected = s.settings.code_agent == agent;
        let avail = s.agents.iter().find(|a| a.id == agent);
        let ready = avail.is_some_and(|a| a.ready);

        list = list.child(
            row()
                .key(format!("ob-agent-{}", agent.as_str()))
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
                .gap(12.0)
                .center_y()
                .justify_between()
                .on_press(move |s: &mut AppState| s.select_code_agent(agent))
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .child(
                            text(agent.label())
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        )
                        .child(
                            text(agent.description())
                                .font(k.ty.small)
                                .color(c.text_muted)
                                .wrap(),
                        ),
                )
                .child(
                    Badge::new(if ready { "Ready" } else { "Configure CLI" })
                        .variant(if ready {
                            BadgeVariant::Accent
                        } else {
                            BadgeVariant::Subtle
                        })
                        .build(k),
                ),
        );
    }

    col()
        .key("onboarding-step-agent")
        .w_full()
        .gap(10.0)
        .child(
            text("Choose Your Coding Agent")
                .font(k.ty.ui_medium)
                .color(c.text_base),
        )
        .child(list)
}

fn render_preferences_step(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let color_idx = match s.settings.color_mode {
        ColorMode::System => Some(0),
        ColorMode::Light => Some(1),
        ColorMode::Dark => Some(2),
    };
    let color_seg = SegmentedControl::new(&["System", "Light", "Dark"], color_idx)
        .label("Color mode")
        .width(None)
        .on_pick(|s: &mut AppState, idx, _| {
            s.settings.color_mode = match idx {
                1 => ColorMode::Light,
                2 => ColorMode::Dark,
                _ => ColorMode::System,
            };
        })
        .build(k);

    let mut lang_row = row().w_full().gap(6.0).flex_wrap();
    for lang in ReviewLanguage::ALL {
        let active = s.settings.review_language == lang;
        lang_row = lang_row.child(
            Button::new(lang.label())
                .variant(if active {
                    ButtonVariant::Submit
                } else {
                    ButtonVariant::Ghost
                })
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| {
                    s.settings.review_language = lang;
                })
                .build(k),
        );
    }

    col()
        .key("onboarding-step-prefs")
        .w_full()
        .gap(14.0)
        .child(
            col()
                .w_full()
                .gap(6.0)
                .child(
                    text("Appearance")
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
                    text("Review Output Language")
                        .font(k.ty.ui_medium)
                        .color(c.text_base),
                )
                .child(lang_row),
        )
}

fn finish_onboarding(s: &mut AppState, tx: &mut Tx) {
    s.settings.onboarding_complete = true;
    save_app_settings_async(s.settings.clone());
    s.screen = Screen::Workspace;
    s.push_toast(
        Tone::Success,
        "Workspace ready",
        Some("Select a pull request or press ⌘R to refresh your inbox.".into()),
        tx,
    );
}
