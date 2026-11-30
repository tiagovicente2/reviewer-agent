pub mod agent;
pub mod github;
pub mod model;
pub mod policy;
pub mod process;
pub mod remote;
pub mod repo;
pub mod state;
pub mod storage;
pub mod view;

use rune::{App, AppSpec, Chrome, Key, KeyEvent, Tx, Waker};
use rune_kit::shell;

use crate::state::{ActiveModal, AppState, Screen, WorkspaceTab};

type SceneDef = (&'static str, fn(&mut AppState));

const SCENES: &[SceneDef] = &[
    ("default", |s| s.load_demo_scene("changes")),
    ("overview", |s| s.load_demo_scene("overview")),
    ("changes", |s| s.load_demo_scene("changes")),
    ("changes-split", |s| s.load_demo_scene("changes-split")),
    ("composer", |s| s.load_demo_scene("composer")),
    ("review", |s| s.load_demo_scene("review")),
    ("modal", |s| s.load_demo_scene("modal")),
    ("generating", |s| s.load_demo_scene("generating")),
    ("loading", |s| s.load_demo_scene("loading")),
    ("settings", |s| s.load_demo_scene("settings")),
    ("settings-models", |s| s.load_demo_scene("settings-models")),
    ("onboarding", |s| s.load_demo_scene("onboarding")),
    ("onboarding-connect", |s| s.load_demo_scene("onboarding-connect")),
    ("onboarding-local", |s| s.load_demo_scene("onboarding-local")),
    ("toasts", |s| s.load_demo_scene("toasts")),
    ("toasts-expanded", |s| s.load_demo_scene("toasts-expanded")),
];

fn init() -> AppState {
    AppState::default()
}

fn setup(s: &mut AppState, waker: Waker) {
    s.image_cache = Some(rune::ImageCache::new(waker.clone()));
    s.waker = Some(waker);
    let args = std::env::args().collect::<Vec<_>>();
    let has_scene_arg = args.iter().any(|a| a == "--scene" || a == "--snap" || a == "--tree");
    if !has_scene_arg {
        s.is_headless_scene = false;
        s.start_bootstrap();
    }
}

fn poll(s: &mut AppState, _elapsed: f64, tx: &mut Tx) -> bool {
    let bg = s.drain_background(tx);
    let toast = s.tick_toasts(tx);
    bg || toast
}

fn on_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if matches!(ev.key, Key::Escape) {
        if s.modal != ActiveModal::None {
            s.modal = ActiveModal::None;
            return true;
        }
        if s.collapse_toast_stack_on_escape(tx) {
            return true;
        }
        if s.instruction_select_open {
            s.instruction_select_open = false;
            return true;
        }
        if s.review_finding_edit.is_some() {
            s.review_finding_edit = None;
            return true;
        }
        if s.inline_composer.is_some() {
            s.inline_composer = None;
            s.diff.set_selection(None);
            s.rebuild_diff_annotations();
            return true;
        }
        if s.screen == Screen::Settings {
            if s.is_settings_dirty() {
                s.modal = ActiveModal::ConfirmDiscardSettings;
            } else {
                s.screen = Screen::Workspace;
            }
            return true;
        }
    }

    if shell::is_sidebar_toggle(ev) {
        s.sidebar.toggle();
        return true;
    }

    if ev.is_command('i') && ev.mods.alt {
        s.inspector.toggle();
        return true;
    }

    if ev.is_command(',') {
        if s.screen == Screen::Settings {
            if s.is_settings_dirty() {
                s.modal = ActiveModal::ConfirmDiscardSettings;
            } else {
                s.screen = Screen::Workspace;
            }
        } else {
            s.screen = Screen::Settings;
        }
        return true;
    }

    if ev.is_command('r') && s.screen == Screen::Workspace {
        s.refresh_inbox();
        return true;
    }

    if ev.is_command('1') && s.screen == Screen::Workspace {
        s.active_tab = WorkspaceTab::Overview;
        return true;
    }
    if ev.is_command('2') && s.screen == Screen::Workspace {
        s.active_tab = WorkspaceTab::Changes;
        return true;
    }
    if ev.is_command('3') && s.screen == Screen::Workspace {
        s.active_tab = WorkspaceTab::Review;
        return true;
    }

    s.screen == Screen::Workspace
        && s.active_tab == WorkspaceTab::Changes
        && tx.focused().is_none()
        && s.diff.key(ev, tx)
}

pub fn app_spec() -> AppSpec<AppState> {
    AppSpec {
        min_size: Some((960.0, 620.0)),
        scenes: SCENES,
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Reviewer Agent", (1340.0, 840.0), init, view::view)
    }
}

fn main() {
    rune::set_app_id("dev.local.reviewer-agent");
    let chrome = Chrome {
        full_size_content: true,
        traffic_lights: Some((16.0, 25.0)),
        drag_regions: true,
    };
    App::new(app_spec()).chrome(chrome).modifier_keys().run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CodeAgent;
    use rune::{Env, Runtime};

    #[test]
    fn switching_agent_updates_models_and_selection() {
        let mut state = AppState {
            is_headless_scene: true,
            ..Default::default()
        };
        state.select_code_agent(CodeAgent::Claude);
        assert_eq!(state.settings.code_agent, CodeAgent::Claude);
        assert!(state.models.iter().any(|m| m.id == "sonnet"));
        assert_eq!(state.settings.model.as_deref(), Some("sonnet"));

        state.select_code_agent(CodeAgent::Codex);
        assert_eq!(state.settings.code_agent, CodeAgent::Codex);
        assert!(!state.models.is_empty());
        assert!(state.models.iter().any(|m| m.id.contains("codex") || m.id.contains("gpt")));
        assert!(state.settings.model.is_some());

        state.select_code_agent(CodeAgent::Opencode);
        assert_eq!(state.settings.code_agent, CodeAgent::Opencode);
        assert!(state.models.iter().any(|m| m.id == "opencode/default"));
        assert_eq!(state.settings.model.as_deref(), Some("opencode/default"));
    }

    #[test]
    fn renders_all_workspace_scenes_headlessly() {
        for &(scene_name, apply_scene) in SCENES {
            let mut state = AppState::default();
            apply_scene(&mut state);
            let mut rt = Runtime::new(state, view::view, (1340.0, 840.0), Env::new(true, 1.0));
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);
            let probe = match scene_name {
                "settings" | "settings-models" => "settings-save-btn",
                "onboarding" | "onboarding-connect" | "onboarding-local" => "onboarding-card",
                "review" => "review-submit-card",
                "modal" => "modal-confirm-submit",
                "generating" => "activity-drawer",
                "loading" => "overview-loading-desc",
                "toasts" | "toasts-expanded" => "toast-region",
                _ => "pr-subheader",
            };
            assert!(
                rt.find(probe).is_some(),
                "scene `{scene_name}` did not render `{probe}`"
            );
            match scene_name {
                "onboarding" => {
                    assert!(rt.find("onboarding-mode-remote").is_some());
                    assert!(rt.find("onboarding-mode-local").is_some());
                }
                "onboarding-connect" => {
                    assert!(rt.find("onboarding-remote-card").is_some());
                    assert!(rt.find("onboarding-cloud-signin").is_some());
                    assert!(rt.find("onboarding-remote-url-input").is_none());
                }
                "onboarding-local" => assert!(rt.find("onboarding-local-gh-card").is_some()),
                "settings" => {
                    assert!(rt.find("settings-nav-rail").is_some());
                    assert!(rt.find("remote-server-card").is_some());
                    assert!(rt.find("settings-remote-url-input").is_none());
                }
                "settings-models" => {
                    assert!(rt.find("settings-nav-rail").is_some());
                    assert!(rt.find("agent-settings-card").is_some());
                    assert!(rt.find("settings-model-filter-input").is_some());
                    assert!(rt.find("settings-model-list").is_some());
                }
                "review" => assert!(rt.find("review-followup-card").is_some()),
                _ => {}
            }
        }
    }
}
