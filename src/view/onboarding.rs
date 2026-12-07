use rune::{col, icon, row, text, Color, El, TextStyle, Tx};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Kit};
use rune_theme_opencode::icons;

use crate::agent::{list_agent_availability, list_available_models_refresh};
use crate::github::check_auth_status_uncached;
use crate::model::{CodeAgent, RemoteConnectionState};
use crate::state::{AppState, BackgroundMsg};
use crate::storage::save_app_settings_async;
use crate::view::settings::remote_auth_messages;

pub fn view(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let step = s.onboarding_step.min(1);
    let remote_mode = s.settings.remote_enabled;

    let body = match step {
        0 => step_mode(k, remote_mode),
        _ if remote_mode => step_connect_cloud(s, k),
        _ => step_connect_local(s, k),
    };

    col()
        .key("onboarding-root")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(c.bg_base)
        .center()
        .padding(32.0)
        .child(
            col()
                .key("onboarding-card")
                .w_full()
                .max_w(560.0)
                .gap(20.0)
                .child(step_header(k, step))
                .child(body),
        )
}

fn step_header(k: &Kit, step: usize) -> El {
    let c = &k.c;
    let step_two = step >= 1;

    col()
        .w_full()
        .gap(12.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    row()
                        .gap(10.0)
                        .center_y()
                        .child(
                            row()
                                .w(28.0)
                                .h(28.0)
                                .radius(k.radius.sm)
                                .fill(c.layer_02)
                                .border(1.0, c.border_weak)
                                .center()
                                .child(icon(&icons::REVIEW_ACTIVE, 15.0).color(c.text_accent)),
                        )
                        .child(
                            text("Reviewer Agent")
                                .font(k.ty.body_medium)
                                .color(c.text_base),
                        ),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(step_chip(k, 1, "Mode", !step_two, step_two))
                        .child(text("—").font(k.ty.small).color(c.text_faint))
                        .child(step_chip(k, 2, "Connect", step_two, false)),
                ),
        )
        .child(
            row()
                .w_full()
                .h(3.0)
                .radius(2.0)
                .fill(c.layer_02)
                .child(
                    row()
                        .h(3.0)
                        .radius(2.0)
                        .grow(if step_two { 1.0 } else { 0.5 })
                        .fill(c.border_focus),
                )
                .children((!step_two).then(|| row().h(3.0).grow(0.5).fill(Color::TRANSPARENT))),
        )
}

fn step_chip(k: &Kit, num: usize, label: &str, active: bool, done: bool) -> El {
    let c = &k.c;
    let fg = if active || done {
        c.text_base
    } else {
        c.text_faint
    };
    let badge_fill = if done {
        c.success.fg
    } else if active {
        c.text_accent
    } else {
        c.layer_02
    };
    let badge_fg = if active || done {
        Color::WHITE
    } else {
        c.text_muted
    };

    row()
        .gap(6.0)
        .center_y()
        .child(
            row()
                .w(18.0)
                .h(18.0)
                .radius(9.0)
                .fill(badge_fill)
                .center()
                .child(
                    text(format!("{num}"))
                        .font(k.ty.small_medium)
                        .color(badge_fg),
                ),
        )
        .child(text(label).font(k.ty.small_medium).color(fg))
}

fn step_mode(k: &Kit, remote_mode: bool) -> El {
    let c = &k.c;
    let heading_style = TextStyle {
        size: 20.0,
        line_height: 26.0,
        ..k.ty.body_medium
    };

    col()
        .w_full()
        .gap(16.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    text("Choose how reviews run")
                        .font(heading_style)
                        .color(c.text_base),
                )
                .child(
                    text("Switch anytime in Settings.")
                        .font(k.ty.ui)
                        .color(c.text_muted),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(mode_card(
                    k,
                    "Cloud Pre-review + Local",
                    "Auto-triage incoming PRs in the background, then run deep local reviews.",
                    &icons::SERVER,
                    Some("Recommended"),
                    remote_mode,
                    true,
                    "onboarding-mode-remote",
                ))
                .child(mode_card(
                    k,
                    "Local Only",
                    "Run reviews directly on this machine with your coding agent.",
                    &icons::MONITOR,
                    None,
                    !remote_mode,
                    false,
                    "onboarding-mode-local",
                )),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .justify_end()
                .gap(8.0)
                .child(
                    Button::new("Skip")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut AppState| s.finish_onboarding())
                        .build(k)
                        .key("onboarding-skip-btn"),
                )
                .child(
                    Button::new("Continue")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Regular)
                        .icon(&icons::ARROW_RIGHT)
                        .on_press(|s: &mut AppState| s.onboarding_step = 1)
                        .build(k)
                        .key("onboarding-next-btn"),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn mode_card(
    k: &Kit,
    title: &str,
    summary: &str,
    icon_data: &'static rune::Icon,
    badge: Option<&str>,
    selected: bool,
    select_remote: bool,
    key_name: &str,
) -> El {
    let c = &k.c;
    col()
        .key(key_name)
        .role("button")
        .label(title)
        .grow(1.0)
        .min_w(0.0)
        .padding(16.0)
        .gap(10.0)
        .radius(k.radius.md)
        .fill(if selected { c.layer_02 } else { c.layer_01 })
        .border(
            if selected { 1.5 } else { 1.0 },
            if selected {
                c.border_focus
            } else {
                c.border_weak
            },
        )
        .hover(c.hover)
        .on_press(move |s: &mut AppState| {
            s.set_onboarding_remote_mode(select_remote);
        })
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    row()
                        .w(30.0)
                        .h(30.0)
                        .radius(k.radius.sm)
                        .fill(c.bg_base)
                        .center()
                        .child(icon(icon_data, 15.0).color(if selected {
                            c.text_accent
                        } else {
                            c.text_muted
                        })),
                )
                .children(badge.map(|b| Badge::new(b).variant(BadgeVariant::Accent).build(k))),
        )
        .child(text(title).font(k.ty.body_medium).color(c.text_base))
        .child(
            text(summary)
                .font(k.ty.small)
                .color(c.text_muted)
                .wrap()
                .min_w(0.0),
        )
}

fn step_connect_cloud(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let configured = s.is_remote_configured();
    let busy = s.remote_auth_busy;
    let heading_style = TextStyle {
        size: 20.0,
        line_height: 26.0,
        ..k.ty.body_medium
    };

    let status_block = if configured {
        let login = s
            .settings
            .remote_github_login
            .as_deref()
            .unwrap_or("connected");
        row()
            .w_full()
            .padding(14.0)
            .radius(k.radius.sm)
            .fill(c.bg_base)
            .border(1.0, c.border_weak)
            .center_y()
            .justify_between()
            .gap(10.0)
            .child(
                row()
                    .gap(10.0)
                    .center_y()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(icon(&icons::CIRCLE_CHECK, 18.0).color(c.success.fg))
                    .child(
                        col()
                            .gap(2.0)
                            .grow(1.0)
                            .min_w(0.0)
                            .child(
                                text(format!("Connected as @{login}"))
                                    .font(k.ty.ui_medium)
                                    .color(c.text_base),
                            )
                            .child(
                                text(match s.remote_connection {
                                    RemoteConnectionState::Connected => {
                                        "Cloud pre-reviews are active"
                                    }
                                    RemoteConnectionState::Connecting => "Syncing inbox...",
                                    _ => "Ready to sync pull requests",
                                })
                                .font(k.ty.small)
                                .color(c.text_muted),
                            ),
                    ),
            )
            .child(
                Button::new("Disconnect")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.disconnect_remote(tx))
                    .build(k)
                    .key("onboarding-cloud-disconnect"),
            )
    } else if busy {
        row()
            .w_full()
            .padding(14.0)
            .radius(k.radius.sm)
            .fill(c.bg_base)
            .border(1.0, c.border_weak)
            .center_y()
            .justify_between()
            .gap(10.0)
            .child(
                text("Signing in with GitHub...")
                    .font(k.ty.ui)
                    .color(c.text_muted),
            )
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| s.cancel_remote_auth())
                    .build(k)
                    .key("onboarding-cloud-cancel"),
            )
    } else {
        row()
            .w_full()
            .padding(14.0)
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
                    .min_w(0.0)
                    .child(
                        text("Sign in with GitHub")
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    )
                    .child(
                        text("Connects your personal cloud reviewer queue.")
                            .font(k.ty.small)
                            .color(c.text_muted)
                            .wrap()
                            .min_w(0.0),
                    ),
            )
            .child(
                Button::new("Sign in with GitHub")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Regular)
                    .icon(&icons::GITHUB)
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                        s.trigger_remote_auto_connect(tx);
                    })
                    .build(k)
                    .key("onboarding-cloud-signin"),
            )
    };

    col()
        .w_full()
        .gap(16.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    text("Connect your account")
                        .font(heading_style)
                        .color(c.text_base),
                )
                .child(
                    text("Sign in once to receive automatic cloud PR reviews.")
                        .font(k.ty.ui)
                        .color(c.text_muted),
                ),
        )
        .child(
            col()
                .key("onboarding-remote-card")
                .w_full()
                .padding(16.0)
                .gap(12.0)
                .radius(k.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_weak)
                .child(gh_cli_card(s, k, "onboarding-cloud-gh"))
                .child(status_block)
                .children(remote_auth_messages(s, k, "onboarding-remote"))
                .child(coding_agent_section(
                    s,
                    k,
                    "Local Coding Agent (for deep reviews)",
                )),
        )
        .child(connect_footer(k, configured || s.auth.authenticated))
}

fn step_connect_local(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let gh_ok = s.auth.authenticated;
    let heading_style = TextStyle {
        size: 20.0,
        line_height: 26.0,
        ..k.ty.body_medium
    };

    col()
        .w_full()
        .gap(16.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    text("Local setup")
                        .font(heading_style)
                        .color(c.text_base),
                )
                .child(
                    text("Confirm GitHub access and pick your coding agent.")
                        .font(k.ty.ui)
                        .color(c.text_muted),
                ),
        )
        .child(
            col()
                .w_full()
                .padding(16.0)
                .gap(14.0)
                .radius(k.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_weak)
                .child(gh_cli_card(s, k, "onboarding-local-gh"))
                .child(coding_agent_section(s, k, "Coding Agent")),
        )
        .child(connect_footer(k, gh_ok))
}

fn gh_cli_card(s: &AppState, k: &Kit, key_prefix: &str) -> El {
    let c = &k.c;
    let gh_ok = s.auth.authenticated;
    let gh_label = if gh_ok {
        format!(
            "GitHub CLI signed in as @{}",
            s.auth.username.as_deref().unwrap_or("github")
        )
    } else {
        "GitHub CLI not signed in".to_string()
    };
    let gh_sub = if gh_ok {
        "Ready to fetch PRs and publish reviews"
    } else {
        "Required to publish reviews and connect to the cloud server"
    };

    row()
        .key(format!("{key_prefix}-card"))
        .w_full()
        .padding(12.0)
        .radius(k.radius.sm)
        .fill(c.bg_base)
        .border(1.0, c.border_weak)
        .center_y()
        .justify_between()
        .gap(10.0)
        .child(
            row()
                .gap(10.0)
                .center_y()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    icon(
                        if gh_ok {
                            &icons::CIRCLE_CHECK
                        } else {
                            &icons::GITHUB
                        },
                        18.0,
                    )
                    .color(if gh_ok { c.success.fg } else { c.text_muted }),
                )
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(gh_label).font(k.ty.ui_medium).color(c.text_base))
                        .child(
                            text(gh_sub)
                                .font(k.ty.small)
                                .color(c.text_muted)
                                .wrap()
                                .min_w(0.0),
                        ),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .children((!gh_ok).then(|| {
                    Button::new("Sign in")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .icon(&icons::GITHUB)
                        .on_press(|s: &mut AppState| s.trigger_github_login())
                        .build(k)
                        .key(format!("{key_prefix}-signin"))
                }))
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
                        .key(format!("{key_prefix}-recheck")),
                ),
        )
}

fn coding_agent_section(s: &AppState, k: &Kit, label: &str) -> El {
    let c = &k.c;
    let mut agent_row = row().w_full().gap(8.0).flex_wrap();
    for agent in CodeAgent::ALL {
        let selected = s.settings.code_agent == agent;
        let avail = s.agents.iter().find(|a| a.id == agent);
        let ready = avail.is_some_and(|a| a.ready);
        let btn_label = if ready {
            format!("{} ✓", agent.label())
        } else {
            agent.label().to_string()
        };
        agent_row = agent_row.child(
            Button::new(btn_label)
                .variant(if selected {
                    ButtonVariant::Submit
                } else {
                    ButtonVariant::Neutral
                })
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| {
                    s.select_code_agent(agent);
                    save_app_settings_async(s.settings.clone());
                })
                .build(k)
                .key(format!("onboarding-agent-{}", agent.as_str())),
        );
    }

    let selected_agent = s.settings.code_agent;
    let selected_avail = s.agents.iter().find(|a| a.id == selected_agent);
    let (status_text, status_color) = match selected_avail {
        Some(a) if a.ready => (
            format!("{} CLI detected and ready.", selected_agent.label()),
            c.success.fg,
        ),
        Some(a) if a.installed => (
            a.reason
                .clone()
                .unwrap_or_else(|| format!("{} CLI installed, needs setup.", selected_agent.label())),
            c.warning.fg,
        ),
        Some(a) => (
            a.reason.clone().unwrap_or_else(|| {
                format!(
                    "{} CLI not found in PATH — install it or pick another agent.",
                    selected_agent.label()
                )
            }),
            c.text_muted,
        ),
        None => (
            format!("Checking {} CLI availability...", selected_agent.label()),
            c.text_muted,
        ),
    };

    col()
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(text(label).font(k.ty.small_medium).color(c.text_muted))
                .child(
                    Button::new("Re-check")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| {
                            let selected = s.settings.code_agent;
                            s.models_loading = true;
                            s.spawn_bg(move |tx, waker| {
                                let agents = list_agent_availability();
                                let models = list_available_models_refresh(selected);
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
                        .key("onboarding-agents-recheck"),
                ),
        )
        .child(agent_row)
        .child(
            text(status_text)
                .font(k.ty.small)
                .color(status_color)
                .wrap()
                .min_w(0.0),
        )
}

fn connect_footer(k: &Kit, ready: bool) -> El {
    row()
        .w_full()
        .center_y()
        .justify_between()
        .child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .icon(&icons::ARROW_LEFT)
                .on_press(|s: &mut AppState| s.onboarding_step = 0)
                .build(k)
                .key("onboarding-back-btn"),
        )
        .child(
            Button::new("Open Workspace")
                .variant(if ready {
                    ButtonVariant::Submit
                } else {
                    ButtonVariant::Neutral
                })
                .control_size(ControlSize::Regular)
                .icon(&icons::ARROW_RIGHT)
                .on_press(|s: &mut AppState| s.finish_onboarding())
                .build(k)
                .key("onboarding-finish-btn"),
        )
}
