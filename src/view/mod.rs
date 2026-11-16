pub mod changes;
pub mod inspector;
pub mod modals;
pub mod onboarding;
pub mod overview;
pub mod review_tab;
pub mod settings;
pub mod sidebar;
pub mod workspace;

use std::time::Duration;

use rune::{col, icon, row, text, Color, Cx, El, ScrollSpec, Spring, TextStyle};
use rune_kit::shell::{PaneMotion, SidebarPeek, SidebarToggle, SplitView};
use rune_kit::{Badge, BadgeVariant, ControlSize, Kit, Toast, ToastRegion};
use rune_theme_opencode::icons;

use crate::model::{ReviewSeverity, Tone, VerdictRecommendation};
use crate::state::{AppState, Screen};

pub fn scroll_y(child: El) -> El {
    col().scroll(ScrollSpec { stick_bottom: false }).child(child)
}

pub fn mono_small(k: &Kit) -> TextStyle {
    TextStyle {
        size: 11.0,
        line_height: 16.0,
        ..k.ty.mono
    }
}

pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let dark = s.settings.color_mode.resolve_dark(cx.system_dark());
    let k = rune_theme_opencode::kit(dark);
    let mut layer: Vec<El> = Vec::new();
    let inset = cx.titlebar_inset();

    let base = match s.screen {
        Screen::Onboarding => onboarding::view(s, k),
        Screen::Settings => settings::view(s, k, inset, &mut layer),
        Screen::Workspace => {
            let left = sidebar::view(s, k);
            let toolbar = workspace::toolbar(s, k);
            let center = workspace::view(s, k, &mut layer);
            let right = inspector::view(s, k);

            SplitView::new(center)
                .sidebar(&s.sidebar, |s: &mut AppState| &mut s.sidebar, left)
                .inspector(&s.inspector, |s: &mut AppState| &mut s.inspector, right)
                .toolbar(toolbar)
                .titlebar_inset(inset)
                .frame_inset(8.0)
                .toolbar_in_panel()
                .sidebar_padding(14.0, 10.0)
                .sidebar_toggle(
                    SidebarToggle::new()
                        .size(ControlSize::Large)
                        .past_lights(16.0)
                        .edge(18.0)
                        .gap(4.0)
                        .in_header()
                        .unread(s.review_generating_key.is_some()),
                )
                .pane_motion(
                    PaneMotion::new()
                        .spring(Spring::new(0.3, 0.0))
                        .scale_with_width(480.0, 0.15, 0.3)
                        .fade_tail(0.15),
                )
                .sidebar_peek(
                    SidebarPeek::new()
                        .edge(16.0, Duration::from_millis(40))
                        .toggle_delay(Duration::from_millis(80))
                        .below(56.0)
                        .hold(15.0, Duration::from_millis(100))
                        .spring(Spring::new(0.18, 0.0)),
                )
                .reduced_motion(cx.is_reduced_motion())
                .build(k)
        }
    };

    modals::build(s, k, &mut layer);

    if !s.toasts.is_empty() {
        let mut region = ToastRegion::new();
        for item in &s.toasts {
            let toast_id = item.id;
            let lead_icon = match item.tone {
                Tone::Success => icon(&icons::CIRCLE_CHECK, 16.0).color(k.c.success.fg),
                Tone::Warning => icon(&icons::WARNING, 16.0).color(k.c.warning.fg),
                Tone::Error | Tone::Danger => icon(&icons::CIRCLE_BAN_SIGN, 16.0).color(k.c.danger.fg),
                Tone::Info => icon(&icons::INFO, 16.0).color(k.c.info.fg),
            };
            let mut t = Toast::new(format!("toast-{toast_id}"), item.title.clone())
                .lead(lead_icon)
                .on_close(move |s: &mut AppState| {
                    s.toasts.retain(|x| x.id != toast_id);
                });
            if let Some(desc) = &item.description {
                t = t.description(desc.clone());
            }
            region = region.toast(t.build(k));
        }
        layer.push(region.build(k));
    }

    rune_kit::root(base, layer)
}

pub fn severity_colors(k: &Kit, severity: ReviewSeverity) -> (Color, Color, Color) {
    match severity {
        ReviewSeverity::Critical => (k.c.danger.bg, k.c.danger.fg, k.c.danger.border),
        ReviewSeverity::High => (k.c.warning.bg, k.c.warning.fg, k.c.warning.border),
        ReviewSeverity::Medium => (k.c.info.bg, k.c.info.fg, k.c.info.border),
        ReviewSeverity::Low => (k.c.layer_02, k.c.text_base, k.c.border_base),
        ReviewSeverity::Info => (k.c.layer_02, k.c.text_muted, k.c.border_weak),
    }
}

pub fn severity_pill(k: &Kit, severity: ReviewSeverity) -> El {
    let (bg, fg, border) = severity_colors(k, severity);
    row()
        .h(18.0)
        .px(6.0)
        .center()
        .radius(4.0)
        .fill(bg)
        .border(0.5, border)
        .child(
            text(severity.label())
                .font(TextStyle {
                    line_height: 11.0,
                    ..k.ty.small_medium
                })
                .color(fg),
        )
}

pub fn verdict_pill(k: &Kit, verdict: VerdictRecommendation) -> El {
    let (bg, fg, border) = match verdict {
        VerdictRecommendation::Approve => (k.c.success.bg, k.c.success.fg, k.c.success.border),
        VerdictRecommendation::RequestChanges => {
            (k.c.danger.bg, k.c.danger.fg, k.c.danger.border)
        }
        VerdictRecommendation::Comment => (k.c.info.bg, k.c.info.fg, k.c.info.border),
    };
    row()
        .h(22.0)
        .px(8.0)
        .gap(5.0)
        .center()
        .radius(4.0)
        .fill(bg)
        .border(0.5, border)
        .child(
            text(verdict.label())
                .font(k.ty.text_small_medium)
                .color(fg),
        )
}

pub fn subtle_badge(k: &Kit, label: impl Into<String>) -> El {
    Badge::new(label).variant(BadgeVariant::Neutral).build(k)
}

pub fn skeleton_bar(k: &Kit, width: Option<f32>, height: f32) -> El {
    let mut b = row()
        .h(height)
        .radius(k.radius.sm)
        .fill(k.c.layer_02)
        .border(0.5, k.c.border_weak);
    b = match width {
        Some(w) => b.w(w),
        None => b.w_full(),
    };
    b
}
