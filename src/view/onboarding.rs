use rune::{col, icon, row, text, El, TextStyle, Tx};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Kit, SegmentedControl, StateColors,
    TextInput,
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
    let step = s.onboarding_step.min(3);

    let header = row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(12.0)
        .child(
            row()
                .gap(12.0)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .center_y()
                .child(
                    row()
                        .size(38.0, 38.0)
                        .radius(k.radius.md)
                        .center()
                        .fill(c.layer_02)
                        .border(1.0, c.border_base)
                        .child(icon(&icons::REVIEW_ACTIVE, 18.0).color(c.text_accent)),
                )
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .child(
                            text("Reviewer Agent")
                                .font(TextStyle {
                                    size: 19.0,
                                    line_height: 24.0,
                                    ..k.ty.body_medium
                                })
                                .color(c.text_base),
                        )
                        .child(
                            text("Set up your pull request workspace — choose local-only or pair with a Coolify pre-reviewer.")
                                .font(k.ty.small)
                                .color(c.text_muted)
                                .wrap(),
                        ),
                ),
        )
        .child(
            Button::new("Skip Setup")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    finish_onboarding(s, tx);
                })
                .build(k)
                .key("onboarding-skip"),
        );

    let progress_rail = render_progress_rail(step, k);

    let step_body = match step {
        0 => render_mode_step(s, k),
        1 => render_connect_step(s, k),
        2 => render_agent_step(s, k),
        _ => render_preferences_step(s, k),
    };

    let prev_control = if step > 0 {
        Button::new("Previous")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Regular)
            .icon(&icons::ARROW_LEFT)
            .on_press(|s: &mut AppState| {
                s.onboarding_step = s.onboarding_step.saturating_sub(1);
            })
            .build(k)
            .key("onboarding-prev")
    } else {
        row().w(96.0)
    };

    let next_control = if step < 3 {
        Button::new("Continue")
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Regular)
            .icon(&icons::ARROW_RIGHT)
            .on_press(|s: &mut AppState| {
                s.onboarding_step = (s.onboarding_step + 1).min(3);
            })
            .build(k)
            .key("onboarding-next")
    } else {
        Button::new("Launch Workspace")
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Regular)
            .icon(&icons::CHECK)
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                finish_onboarding(s, tx);
            })
            .build(k)
            .key("onboarding-finish")
    };

    let nav_row = row()
        .w_full()
        .pt(14.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], c.border_weak)
        .center_y()
        .justify_between()
        .gap(12.0)
        .child(prev_control)
        .child(
            text(format!("Step {} of 4", step + 1))
                .font(k.ty.small)
                .color(c.text_faint),
        )
        .child(next_control);

    let wizard_card = k.elevate(
        col()
            .key("onboarding-card")
            .w_full()
            .max_w(820.0)
            .padding(28.0)
            .gap(20.0)
            .radius(k.radius.xl)
            .fill(c.layer_01)
            .border(1.0, c.border_base)
            .child(header)
            .child(progress_rail)
            .child(step_body)
            .child(nav_row),
        &k.elevation.floating,
    );

    scroll_y(
        col()
            .key("onboarding-screen")
            .w_full()
            .min_h(680.0)
            .padding(28.0)
            .center()
            .child(wizard_card),
    )
    .key("onboarding-scroll")
    .w_full()
    .h_full()
    .min_h(0.0)
    .fill(c.page)
}

fn render_progress_rail(step: usize, k: &Kit) -> El {
    let c = &k.c;
    let labels = ["Mode", "Connect", "Agent", "Finish"];
    let mut rail = row()
        .key("onboarding-steps")
        .w_full()
        .gap(8.0)
        .center_y();

    for (idx, label) in labels.iter().enumerate() {
        let done = idx < step;
        let current = idx == step;

        let mut circle = row().size(22.0, 22.0).radius(11.0).center();
        if done {
            circle = circle
                .fill(c.success.bg)
                .border(1.0, c.success.border)
                .child(icon(&icons::CHECK_SMALL, 12.0).color(c.success.fg));
        } else if current {
            circle = circle.fill(c.bg_accent).child(
                text(format!("{}", idx + 1))
                    .font(k.ty.small_medium)
                    .color(c.submit_fg),
            );
        } else {
            circle = circle
                .fill(c.layer_02)
                .border(1.0, c.border_weak)
                .child(
                    text(format!("{}", idx + 1))
                        .font(k.ty.small_medium)
                        .color(c.text_faint),
                );
        }

        let item = row()
            .key(format!("onboarding-step-item-{idx}"))
            .role("button")
            .label(*label)
            .px(8.0)
            .py(5.0)
            .gap(8.0)
            .radius(k.radius.sm)
            .center_y()
            .hover(c.hover)
            .on_press(move |s: &mut AppState| {
                s.onboarding_step = idx;
            })
            .child(circle)
            .child(
                text(*label)
                    .font(k.ty.small_medium)
                    .color(if current || done {
                        c.text_base
                    } else {
                        c.text_faint
                    }),
            );

        rail = rail.child(item);
        if idx + 1 < labels.len() {
            rail = rail.child(
                row()
                    .h(1.0)
                    .grow(1.0)
                    .min_w(16.0)
                    .fill(if done { c.success.border } else { c.border_weak }),
            );
        }
    }

    rail
}

fn render_mode_step(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let remote_selected = s.settings.remote_enabled;

    let remote_card = render_mode_card(
        k,
        "onboarding-mode-remote",
        remote_selected,
        &icons::SERVER,
        &c.info,
        "Recommended",
        BadgeVariant::Accent,
        "Remote Server + Local",
        "Connect a self-hosted Coolify pre-reviewer so PRs arrive already analyzed before you open them.",
        &[
            "Background pre-reviews on every new commit",
            "Live inbox sync & streaming follow-ups (SSE)",
            "Fork any server session locally into a worktree",
        ],
        &icons::LOCK,
        "Server is read-only · GitHub publish stays local",
        |s: &mut AppState| s.set_onboarding_remote_mode(true),
    );

    let local_card = render_mode_card(
        k,
        "onboarding-mode-local",
        !remote_selected,
        &icons::MONITOR,
        &c.success,
        "Zero Infra",
        BadgeVariant::Subtle,
        "Local-Only Workspace",
        "Run reviews directly on this machine using your GitHub CLI and local coding agents.",
        &[
            "Zero server setup or shared credentials",
            "Works with Pi, Claude Code, OpenCode & Codex",
            "Isolated read-only local git worktrees",
        ],
        &icons::SHIELD,
        "100% on-device · direct GitHub CLI",
        |s: &mut AppState| s.set_onboarding_remote_mode(false),
    );

    let trust_summary = if remote_selected {
        "Remote server watches PRs read-only and prepares Pi sessions; all GitHub approvals and inline comments publish strictly from your Mac or Linux desktop."
    } else {
        "Everything stays on this machine: GitHub CLI fetches PRs, local agents inspect isolated detached worktrees, and nothing runs outside your device."
    };

    col()
        .key("onboarding-step-mode")
        .w_full()
        .gap(16.0)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    text("Choose how Reviewer Agent runs")
                        .font(TextStyle {
                            size: 16.0,
                            line_height: 22.0,
                            ..k.ty.body_medium
                        })
                        .color(c.text_base),
                )
                .child(
                    text("Pick your default workflow. You can switch modes or add a Coolify server anytime in Settings.")
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(16.0)
                .child(remote_card)
                .child(local_card),
        )
        .child(
            row()
                .key("onboarding-mode-trust-strip")
                .w_full()
                .px(14.0)
                .py(10.0)
                .gap(10.0)
                .radius(k.radius.md)
                .fill(c.bg_base)
                .border(1.0, c.border_weak)
                .center_y()
                .child(icon(&icons::SHIELD, 15.0).color(c.text_accent))
                .child(
                    text(trust_summary)
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .wrap(),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_mode_card(
    k: &Kit,
    key_id: &'static str,
    selected: bool,
    lead_icon: &'static rune::Icon,
    tint: &StateColors,
    badge_label: &'static str,
    badge_variant: BadgeVariant,
    title: &'static str,
    description: &'static str,
    bullets: &[&'static str; 3],
    footer_icon: &'static rune::Icon,
    footer_label: &'static str,
    on_press: fn(&mut AppState),
) -> El {
    let c = &k.c;

    let icon_tile = row()
        .size(40.0, 40.0)
        .radius(k.radius.md)
        .center()
        .fill(if selected { tint.bg } else { c.layer_02 })
        .border(1.0, if selected { tint.border } else { c.border_weak })
        .child(icon(lead_icon, 20.0).color(if selected { tint.fg } else { c.icon_muted }));

    let selector_ring = if selected {
        icon(&icons::CIRCLE_CHECK_BOLD, 18.0).color(c.text_accent)
    } else {
        row()
            .size(18.0, 18.0)
            .radius(9.0)
            .border(1.5, c.border_strong)
    };

    let mut bullet_col = col().w_full().gap(6.0);
    for line in bullets {
        bullet_col = bullet_col.child(
            row()
                .w_full()
                .gap(8.0)
                .items_start()
                .child(col().pt(2.0).child(icon(&icons::CHECK_SMALL, 13.0).color(c.success.fg)))
                .child(
                    text(*line)
                        .font(k.ty.small)
                        .color(c.text_base)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }

    col()
        .key(key_id)
        .role("button")
        .label(title)
        .grow(1.0)
        .min_w(0.0)
        .padding(20.0)
        .gap(14.0)
        .radius(k.radius.lg)
        .fill(if selected { c.layer_02 } else { c.bg_base })
        .border(
            if selected { 1.5 } else { 1.0 },
            if selected {
                c.border_focus
            } else {
                c.border_weak
            },
        )
        .hover(c.hover)
        .on_press(on_press)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(8.0)
                .child(
                    row()
                        .gap(10.0)
                        .center_y()
                        .child(icon_tile)
                        .child(Badge::new(badge_label).variant(badge_variant).build(k)),
                )
                .child(selector_ring),
        )
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    text(title)
                        .font(TextStyle {
                            size: 15.0,
                            line_height: 20.0,
                            ..k.ty.ui_medium
                        })
                        .color(c.text_base),
                )
                .child(
                    text(description)
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                ),
        )
        .child(bullet_col)
        .child(
            row()
                .w_full()
                .px(8.0)
                .py(5.0)
                .gap(6.0)
                .radius(k.radius.sm)
                .fill(c.bg_base)
                .border(0.5, c.border_weak)
                .center_y()
                .child(icon(footer_icon, 12.0).color(c.icon_muted))
                .child(
                    text(footer_label)
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .wrap(),
                ),
        )
}

fn render_connect_step(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let mut container = col().key("onboarding-step-connect").w_full().gap(12.0);

    if s.settings.remote_enabled {
        container = container
            .child(render_remote_connect_card(s, k))
            .child(render_local_gh_card(s, k, false));
    } else {
        container = container.child(render_local_gh_card(s, k, true));
    }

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

fn render_remote_connect_card(s: &AppState, k: &Kit) -> El {
    let c = &k.c;
    let configured = s.is_remote_configured();
    let oauth_available = s
        .remote_health
        .as_ref()
        .map(|h| h.oauth_configured)
        .unwrap_or(false);
    let oauth_explicitly_off = s
        .remote_health
        .as_ref()
        .is_some_and(|h| !h.oauth_configured);

    let url_input = TextInput::new(&s.remote_server_url_edit)
        .label("Coolify Server URL")
        .placeholder("https://reviewer.arpgg.io")
        .leading_icon(&icons::SERVER)
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.remote_server_url_edit)
        .on_submit(|s: &mut AppState, _| s.trigger_remote_health_check())
        .build(k)
        .key("onboarding-remote-url-input");

    let mut card = col()
        .key("onboarding-remote-card")
        .w_full()
        .padding(18.0)
        .gap(12.0)
        .radius(k.radius.lg)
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
                            text("Connect Coolify Pre-Reviewer")
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        ),
                )
                .child(remote_connection_pill(s, k)),
        )
        .child(
            text("Enter your Coolify server URL, verify it is reachable, then sign in with local GitHub CLI or browser OAuth.")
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
                    Button::new("Test Connection")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Regular)
                        .icon(&icons::REFRESH)
                        .on_press(|s: &mut AppState| s.trigger_remote_health_check())
                        .build(k)
                        .key("onboarding-remote-check-btn"),
                ),
        );

    if s.remote_auth_busy {
        card = card.child(
            row().w_full().gap(8.0).center_y().child(
                Button::new("Cancel Sign-In")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .icon(k.glyph.close)
                    .on_press(|s: &mut AppState| s.cancel_remote_auth())
                    .build(k)
                    .key("onboarding-remote-cancel-btn"),
            ),
        );
    } else if configured {
        let mut stats = format!(
            "Connected as @{}",
            s.settings.remote_github_login.as_deref().unwrap_or("user")
        );
        if let Some(me) = &s.remote_me {
            stats.push_str(&format!(
                " · {} tracked PRs · {} ready reviews",
                me.tracked_pr_count, me.ready_review_count
            ));
        }
        card = card.child(
            row()
                .w_full()
                .px(12.0)
                .py(8.0)
                .radius(k.radius.sm)
                .fill(c.success.bg)
                .border(1.0, c.success.border)
                .center_y()
                .justify_between()
                .gap(8.0)
                .flex_wrap()
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .child(icon(&icons::CIRCLE_CHECK_BOLD, 15.0).color(c.success.fg))
                        .child(
                            text(stats)
                                .font(k.ty.small_medium)
                                .color(c.success.fg)
                                .wrap(),
                        )
                        .key("onboarding-remote-connected-badge"),
                )
                .child(
                    Button::new("Disconnect")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.disconnect_remote(tx))
                        .build(k)
                        .key("onboarding-remote-disconnect-btn"),
                ),
        );
    } else {
        let mut actions = row().w_full().gap(8.0).flex_wrap().center_y();
        if oauth_available {
            actions = actions
                .child(
                    Button::new("Sign in with GitHub (OAuth)")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .icon(&icons::GITHUB)
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                            s.trigger_remote_oauth_login(tx)
                        })
                        .build(k)
                        .key("onboarding-remote-oauth-btn"),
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
                        .key("onboarding-remote-gh-share-btn"),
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
                        .key("onboarding-remote-gh-share-btn"),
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
                        .key("onboarding-remote-oauth-btn"),
                );
        }
        card = card.child(actions);
        if oauth_explicitly_off {
            card = card.child(
                text("Browser OAuth is not configured on this server — use Connect via local gh.")
                    .font(k.ty.small)
                    .color(c.text_muted)
                    .wrap(),
            );
        }
    }

    if let Some(msgs) = remote_auth_messages(s, k, "onboarding-remote") {
        card = card.child(msgs);
    }

    card
}

fn render_local_gh_card(s: &AppState, k: &Kit, focused_local: bool) -> El {
    let c = &k.c;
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
        Badge::new("Sign-in required")
            .variant(BadgeVariant::Neutral)
            .build(k)
    };

    let header_row = row()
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
                    text("Local GitHub CLI")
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
                    .build(k)
                    .key("onboarding-gh-recheck-btn"),
                )
                .children((!s.auth.authenticated).then(|| {
                    Button::new(if s.auth_loading {
                        "Signing in..."
                    } else {
                        "Sign in with Browser"
                    })
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Small)
                    .disabled(s.auth_loading)
                    .on_press(|s: &mut AppState| s.trigger_github_login())
                    .build(k)
                    .key("onboarding-gh-login-btn")
                })),
        );

    let mut card = col()
        .key("onboarding-local-gh-card")
        .w_full()
        .padding(if focused_local { 18.0 } else { 14.0 })
        .gap(if focused_local { 12.0 } else { 8.0 })
        .radius(if focused_local {
            k.radius.lg
        } else {
            k.radius.md
        })
        .fill(c.bg_base)
        .border(1.0, c.border_weak)
        .child(header_row)
        .child(
            text(if focused_local {
                "Reviewer Agent uses your local GitHub CLI directly for everything — zero tokens stored outside gh."
            } else {
                "Used locally to publish inline comments, submit approvals, and pair with Coolify in one click."
            })
            .font(k.ty.small)
            .color(c.text_muted)
            .wrap(),
        );

    if focused_local {
        let mut caps = col().w_full().gap(6.0);
        for item in [
            "Fetch pull requests where your review is requested",
            "Download unified diffs and existing review threads",
            "Publish your approved inline comments and review verdicts",
        ] {
            caps = caps.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(icon(&icons::CHECK_SMALL, 13.0).color(c.success.fg))
                    .child(text(item).font(k.ty.small).color(c.text_base).wrap()),
            );
        }
        card = card.child(caps).child(
            row()
                .w_full()
                .pt(4.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], c.border_weak)
                .center_y()
                .justify_between()
                .child(
                    Button::new("Prefer background pre-reviews? Switch to Remote Server")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .icon(&icons::SERVER)
                        .on_press(|s: &mut AppState| {
                            s.set_onboarding_remote_mode(true);
                            s.onboarding_step = 0;
                        })
                        .build(k)
                        .key("onboarding-switch-remote-btn"),
                ),
        );
    }

    card
}

fn render_agent_step(s: &AppState, k: &Kit) -> El {
    let c = &k.c;

    let cards: Vec<El> = CodeAgent::ALL
        .into_iter()
        .map(|agent| render_agent_card(s, k, agent))
        .collect();

    let mut grid = col().w_full().gap(10.0);
    for pair in cards.chunks(2) {
        let mut r = row().w_full().gap(10.0);
        for card in pair {
            r = r.child(card.clone());
        }
        grid = grid.child(r);
    }

    let active_model_id = s
        .settings
        .model
        .as_deref()
        .filter(|id| !id.is_empty())
        .or_else(|| s.models.first().map(|m| m.id.as_str()))
        .unwrap_or("");

    let mut model_chips = row().w_full().gap(8.0).flex_wrap().center_y();
    for m in s.models.iter().take(8) {
        let model_id = m.id.clone();
        let active = active_model_id == model_id;
        let display_label = if !m.label.is_empty() && m.label != m.id {
            m.label.clone()
        } else {
            m.id.clone()
        };

        let mut chip = row()
            .key(format!("ob-model-chip-{model_id}"))
            .role("button")
            .label(&display_label)
            .h(30.0)
            .px(10.0)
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
            chip = chip.child(icon(&icons::CHECK, 12.0).color(c.text_accent));
        }

        chip = chip.child(
            text(display_label)
                .font(if active { k.ty.small_medium } else { k.ty.small })
                .color(if active { c.text_base } else { c.text_muted }),
        );
        model_chips = model_chips.child(chip);
    }

    let subtitle = if s.settings.remote_enabled {
        "Used when forking remote Pi sessions locally or running offline reviews in detached worktrees."
    } else {
        "Select the local CLI agent used to analyze pull requests inside isolated read-only worktrees."
    };

    col()
        .key("onboarding-step-agent")
        .w_full()
        .gap(14.0)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    text("Choose Your Local Coding Agent")
                        .font(TextStyle {
                            size: 16.0,
                            line_height: 22.0,
                            ..k.ty.body_medium
                        })
                        .color(c.text_base),
                )
                .child(text(subtitle).font(k.ty.small).color(c.text_muted).wrap()),
        )
        .child(grid)
        .child(
            col()
                .w_full()
                .gap(8.0)
                .padding(14.0)
                .radius(k.radius.md)
                .fill(c.bg_base)
                .border(1.0, c.border_weak)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .justify_between()
                        .child(
                            text(format!("Active Model ({})", s.settings.code_agent.label()))
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        )
                        .child(
                            text(if active_model_id.is_empty() {
                                "Agent default".to_string()
                            } else {
                                active_model_id.to_string()
                            })
                            .font(mono_small(k))
                            .color(c.text_muted),
                        ),
                )
                .child(if s.models.is_empty() {
                    text("No models cached yet — the agent CLI default model will be used.")
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .wrap()
                } else {
                    model_chips
                }),
        )
}

fn render_agent_card(s: &AppState, k: &Kit, agent: CodeAgent) -> El {
    let c = &k.c;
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

    let mut top_row = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .justify_between()
        .child(
            row()
                .gap(6.0)
                .center_y()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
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
        .child(status_badge);

    if s.settings.remote_enabled && agent == CodeAgent::Pi {
        top_row = top_row.child(
            Badge::new("Best for Local Fork")
                .variant(BadgeVariant::Subtle)
                .build(k),
        );
    }

    col()
        .key(format!("ob-agent-{}", agent.as_str()))
        .role("button")
        .label(agent.label())
        .grow(1.0)
        .min_w(0.0)
        .padding(14.0)
        .gap(6.0)
        .radius(k.radius.md)
        .fill(if selected { c.layer_02 } else { c.bg_base })
        .border(
            if selected { 1.5 } else { 1.0 },
            if selected {
                c.border_focus
            } else {
                c.border_weak
            },
        )
        .hover(c.hover)
        .on_press(move |s: &mut AppState| s.select_code_agent(agent))
        .child(top_row)
        .child(
            text(agent.description())
                .font(k.ty.small)
                .color(c.text_muted)
                .wrap(),
        )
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

    let workflow_value = if s.settings.remote_enabled {
        let url_label = s
            .settings
            .remote_server_url
            .as_deref()
            .map(|u| u.trim_start_matches("https://").trim_start_matches("http://"))
            .filter(|u| !u.is_empty())
            .unwrap_or("Server URL pending");
        format!("Remote Server + Local ({url_label})")
    } else {
        "Local-Only Desktop".to_string()
    };

    let (gh_value, gh_color) = if let Some(user) = s
        .settings
        .remote_github_login
        .as_deref()
        .filter(|_| s.is_remote_configured())
        .or(s.auth.username.as_deref().filter(|_| s.auth.authenticated))
    {
        (format!("@{user} · Ready"), c.success.fg)
    } else {
        ("Not signed in yet".to_string(), c.warning.fg)
    };

    let model_name = s
        .settings
        .model
        .as_deref()
        .filter(|m| !m.trim().is_empty())
        .unwrap_or("Agent default");
    let agent_value = format!("{} · {}", s.settings.code_agent.label(), model_name);
    let prefs_value = format!(
        "{} · {}",
        s.settings.color_mode.label(),
        s.settings.review_language.label()
    );

    let summary_card = col()
        .key("onboarding-summary-card")
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(k.radius.lg)
        .fill(c.bg_base)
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
                        .child(icon(&icons::CIRCLE_CHECK_BOLD, 15.0).color(c.text_accent))
                        .child(
                            text("Ready to launch")
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        ),
                )
                .child(remote_connection_pill(s, k)),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(summary_cell(k, "Workflow Mode", workflow_value, c.text_base))
                .child(summary_cell(k, "GitHub Identity", gh_value, gh_color)),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(summary_cell(k, "Local Coding Agent", agent_value, c.text_base))
                .child(summary_cell(k, "Preferences", prefs_value, c.text_base)),
        );

    col()
        .key("onboarding-step-prefs")
        .w_full()
        .gap(16.0)
        .child(
            row()
                .w_full()
                .gap(16.0)
                .items_start()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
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
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(6.0)
                        .child(
                            text("Review Output Language")
                                .font(k.ty.ui_medium)
                                .color(c.text_base),
                        )
                        .child(lang_row),
                ),
        )
        .child(summary_card)
}

fn summary_cell(k: &Kit, label: &str, value: String, value_color: rune::Color) -> El {
    let c = &k.c;
    col()
        .grow(1.0)
        .min_w(0.0)
        .padding(10.0)
        .gap(3.0)
        .radius(k.radius.sm)
        .fill(c.layer_01)
        .border(0.5, c.border_weak)
        .child(text(label).font(k.ty.small).color(c.text_faint))
        .child(
            text(value)
                .font(k.ty.small_medium)
                .color(value_color)
                .wrap(),
        )
}

fn finish_onboarding(s: &mut AppState, tx: &mut Tx) {
    s.settings.onboarding_complete = true;
    save_app_settings_async(s.settings.clone());
    s.screen = Screen::Workspace;
    if s.is_remote_configured() {
        s.start_remote_sse();
    }
    s.refresh_inbox();
    s.push_toast(
        Tone::Success,
        "Workspace ready",
        Some("Select a pull request or press ⌘R to refresh your inbox.".into()),
        tx,
    );
}
