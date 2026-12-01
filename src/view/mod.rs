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

use rune::{
    col, icon, row, text, Color, Cursor, Curve, Cx, Easing, Edge, El, ScrollSpec, Spring,
    TextStyle, Transition, Tx,
};
use rune_kit::shell::{PaneMotion, SidebarPeek, SidebarToggle, SplitView};
use rune_kit::toast_stack::{
    ToastPlacement, CONTENT_FADE_SECS, FADE_SECS, MOVE_SECS, PEEK, VISIBLE,
};
use rune_kit::{Badge, BadgeVariant, ControlSize, Kit};
use rune_theme_opencode::icons;

use crate::model::{ReviewSeverity, Tone, VerdictRecommendation};
use crate::state::{AppState, Screen, ToastClickAction, ToastItem};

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
            let toolbar = workspace::toolbar(s, k, &mut layer);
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

    if let Some(region) = build_toast_region(s, k) {
        layer.push(region);
    }

    rune_kit::root(base, layer)
}

fn toast_lead_icon(tone: Tone, k: &Kit) -> El {
    match tone {
        Tone::Success => icon(&icons::CIRCLE_CHECK, 16.0).color(k.c.success.fg),
        Tone::Warning => icon(&icons::WARNING, 16.0).color(k.c.warning.fg),
        Tone::Error | Tone::Danger => icon(&icons::CIRCLE_BAN_SIGN, 16.0).color(k.c.danger.fg),
        Tone::Info => icon(&icons::INFO, 16.0).color(k.c.info.fg),
    }
}

fn toast_action_label(action: ToastClickAction) -> Option<&'static str> {
    match action {
        ToastClickAction::OpenErrorLog => Some("Open error log"),
        ToastClickAction::OpenReviewTab => Some("Open AI Review"),
        ToastClickAction::Dismiss => None,
    }
}

fn build_toast_card(
    toast_id: u64,
    item: &ToastItem,
    placement: ToastPlacement,
    measured: bool,
    k: &Kit,
) -> El {
    let move_anim = Curve::tween(MOVE_SECS, Easing::cubic(0.2, 0.0, 0.0, 1.0));
    let fade_anim = Curve::tween(FADE_SECS, Easing::EASE_OUT);
    let content_anim = Curve::tween(CONTENT_FADE_SECS, Easing::EASE);
    let click_action = item.action;

    let mut copy = col().grow(1.0).shrink().gap(3.0).child(
        text(item.title.clone())
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .wrap(),
    );
    if let Some(desc) = &item.description {
        copy = copy.child(
            text(desc.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    if let Some(action_label) = toast_action_label(click_action) {
        let mut action_chip = row()
            .key(format!("toast-action-{toast_id}"))
            .self_start()
            .mt(4.0)
            .px(8.0)
            .py(3.0)
            .radius(5.0)
            .border(1.0, k.c.border_weak)
            .fill(k.c.layer_02)
            .cursor(Cursor::Pointer)
            .child(
                text(action_label)
                    .font(k.ty.small_medium)
                    .color(k.c.text_base),
            );
        if placement.visible {
            action_chip = action_chip.on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                s.trigger_toast_press(toast_id, click_action, tx);
            });
        }
        copy = copy.child(k.interactive(action_chip));
    }

    let mut close_btn = col()
        .key(format!("toast-close-{toast_id}"))
        .padding(4.0)
        .radius(4.0)
        .cursor(Cursor::Pointer)
        .child(icon(&icons::CLOSE, 13.0).color(k.c.text_muted));
    if placement.visible {
        close_btn = close_btn.on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            s.dismiss_toast(toast_id, tx);
        });
    }
    let close_btn = k.interactive(close_btn);

    let mut content = row()
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .items_start()
        .opacity(if placement.content { 1.0 } else { 0.0 })
        .opacity_motion(content_anim)
        .child(col().pt(2.0).child(toast_lead_icon(item.tone, k)))
        .child(copy)
        .child(close_btn)
        .on_layout(move |s: &mut AppState, rect: [f32; 4]| {
            s.record_toast_height(toast_id, rect[3]);
        });

    let clamp_height = measured || !placement.content;
    if clamp_height {
        content = content.pin(Some(0.0), Some(0.0), Some(0.0), None);
    }

    let border_color = if matches!(item.tone, Tone::Error | Tone::Danger) {
        k.c.danger.border
    } else {
        k.c.border_weak
    };

    let mut clipped_inner = col().w_full().clip_rounded(8.0).child(content);
    let mut card = col()
        .key(format!("toast-{toast_id}"))
        .w_full()
        .radius(8.0)
        .fill(k.c.layer_01)
        .border(1.0, border_color)
        .cursor(Cursor::Pointer);
    if clamp_height {
        clipped_inner = clipped_inner.h_full();
        card = card.h_full();
    }
    card = card.child(clipped_inner);
    if placement.visible {
        card = card.on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            s.trigger_toast_press(toast_id, click_action, tx);
        });
    }
    let surface = k.elevate(k.interactive(card), &k.elevation.floating);

    let mut slot = col()
        .key(format!("toast-slot-{toast_id}"))
        .pin(None, None, Some(0.0), Some(0.0))
        .w(320.0);
    if clamp_height {
        slot = slot.h(placement.height);
    }
    slot
        .paint_order(-(placement.index as i16))
        .origin(0.5, 0.0)
        .scale(placement.scale)
        .scale_motion(move_anim)
        .offset(0.0, -placement.lift)
        .offset_motion(move_anim)
        .opacity(if placement.visible { 1.0 } else { 0.0 })
        .opacity_motion(fade_anim)
        .motion(Spring::new(MOVE_SECS, 0.0))
        .transition(Transition::move_edge(Edge::Bottom))
        .child(surface)
}

fn build_toast_region(s: &AppState, k: &Kit) -> Option<El> {
    let entries = s.toast_stack.entries();
    if entries.is_empty() {
        return None;
    }

    let front_h = entries
        .last()
        .map(|front| s.toast_height(front.id))
        .unwrap_or(56.0);
    let region_h = if s.toast_stack.stack().expanded() {
        entries
            .iter()
            .rev()
            .take(VISIBLE)
            .filter_map(|entry| {
                s.toast_stack
                    .place(entry.id, |id| s.toast_height(id))
                    .map(|p| p.lift + s.toast_height(entry.id))
            })
            .reduce(f32::max)
            .unwrap_or(front_h)
    } else {
        front_h + (entries.len().min(VISIBLE).saturating_sub(1) as f32) * PEEK
    };

    let mut region = col()
        .key("toast-region")
        .pin(None, None, Some(32.0), Some(48.0))
        .w(320.0)
        .h(region_h)
        .motion(Spring::new(MOVE_SECS, 0.0))
        .on_hover_change(|s: &mut AppState, hovered: bool, tx: &mut Tx| {
            s.set_toast_hover(hovered, tx);
        });

    for entry in entries {
        if let Some(placement) = s.toast_stack.place(entry.id, |id| s.toast_height(id)) {
            let measured = s.toast_heights.contains_key(&entry.id);
            region = region.child(build_toast_card(
                entry.id,
                &entry.options,
                placement,
                measured,
                k,
            ));
        }
    }

    Some(region)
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
