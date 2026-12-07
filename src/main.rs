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
    ("review-clean", |s| s.load_demo_scene("review-clean")),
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
    let jump = s.drain_pending_diff_jump(tx);
    s.persist_panel_layout_if_changed(tx);
    bg || toast || jump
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
        if s.review_menu_open {
            s.review_menu_open = false;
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
                "review" => "review-decision-bar",
                "review-clean" => "review-clean-empty",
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
                    assert!(rt.find("onboarding-cloud-gh-card").is_some());
                    assert!(rt.find("onboarding-cloud-signin").is_some());
                    assert!(rt.find("onboarding-agents-recheck").is_some());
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
                "review" => assert!(rt.find("review-followup-bar").is_some()),
                "review-clean" => {
                    assert!(rt.find("review-decision-bar").is_some());
                    assert!(rt.find("review-followup-bar").is_some());
                    assert!(rt.find("findings-filter-segmented").is_none());
                }
                _ => {}
            }
        }
    }

    #[test]
    fn clicking_diff_file_header_row_toggles_collapse() {
        let mut state = AppState::default();
        state.load_demo_scene("changes");
        let mut rt = Runtime::new(state, view::view, (1340.0, 840.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let (copy_x, header_y) = rt.find("copy-path-0").expect("copy-path-0 rendered");
        let click = |rt: &mut Runtime<AppState>, x: f32, y: f32, t: f64| {
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(t);
            rt.frame(t + 0.016);
        };

        assert!(!rt.state.diff.collapsed(0));

        // Clicking the middle of the file header bar collapses the file.
        click(&mut rt, copy_x - 240.0, header_y, 0.1);
        assert!(
            rt.state.diff.collapsed(0),
            "clicking middle of file header row should collapse file 0"
        );

        // Clicking it again expands the file.
        click(&mut rt, copy_x - 240.0, header_y, 0.2);
        assert!(
            !rt.state.diff.collapsed(0),
            "clicking middle of file header row again should expand file 0"
        );

        // Clicking the Copy path icon button must not toggle collapse.
        click(&mut rt, copy_x, header_y, 0.3);
        assert!(
            !rt.state.diff.collapsed(0),
            "clicking copy-path-0 must not collapse file 0"
        );

        // Clicking inside the left sidebar at the same y must not toggle collapse.
        click(&mut rt, 60.0, header_y, 0.4);
        assert!(
            !rt.state.diff.collapsed(0),
            "clicking left sidebar at header_y must not bleed into diff header"
        );
    }

    #[test]
    fn review_menu_and_ask_ai_hidden_while_running() {
        let mut state = AppState::default();
        state.load_demo_scene("review-clean");
        let mut rt = Runtime::new(state, view::view, (1340.0, 840.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        assert!(rt.find("review-followup-bar").is_some());
        let (menu_x, menu_y) = rt
            .find("toolbar-review-menu-btn")
            .expect("toolbar-review-menu-btn rendered when remote is configured");
        assert!(rt.find("toolbar-review-menu-menu").is_none());

        rt.pointer_move(menu_x, menu_y);
        rt.pointer_down(menu_x, menu_y);
        rt.pointer_up(menu_x, menu_y);
        rt.frame(0.1);
        rt.frame(0.116);
        assert!(rt.state.review_menu_open);
        assert!(rt.find("toolbar-review-menu-menu").is_some());

        rt.update(|s, _| s.review_generating_key = Some("anomalyco/rune#142".into()));
        rt.frame(0.2);
        rt.frame(0.216);
        assert!(
            rt.find("review-followup-bar").is_none(),
            "Ask AI bar must stay hidden while a review is running"
        );

        rt.update(|s, _| s.review_generating_key = None);
        rt.frame(0.3);
        rt.frame(0.316);
        assert!(
            rt.find("review-followup-bar").is_some(),
            "Ask AI bar must reappear once review finishes"
        );

        rt.update(|s, _| s.activity_drawer_open = true);
        rt.frame(0.4);
        rt.frame(0.416);
        assert!(
            rt.find("review-followup-bar").is_none(),
            "Ask AI bar must stay hidden while Agent Transcript drawer is open"
        );

        rt.update(|s, _| s.activity_drawer_open = false);
        rt.frame(0.5);
        rt.frame(0.516);
        assert!(
            rt.find("review-followup-bar").is_some(),
            "Ask AI bar must reappear once Agent Transcript drawer closes"
        );
    }

    #[test]
    fn opening_finding_in_changes_scrolls_to_target_file() {
        use crate::model::{
            GeneratedReview, ReviewFinding, ReviewSeverity, VerdictRecommendation,
        };
        use rune_kit::diff::{self, DiffState};

        let mut unified = String::new();
        for idx in 0..12 {
            unified.push_str(&format!(
                "diff --git a/src/module_{idx:02}.rs b/src/module_{idx:02}.rs\n\
                 new file mode 100644\n\
                 --- /dev/null\n\
                 +++ b/src/module_{idx:02}.rs\n\
                 @@ -0,0 +1,20 @@\n"
            ));
            for line in 1..=20 {
                unified.push_str(&format!("+pub fn f_{idx:02}_{line:02}() -> usize {{ {line} }}\n"));
            }
        }

        let mut state = AppState::default();
        state.load_demo_scene("review");
        state.active_follow_ups.clear();
        state.diff = DiffState::new(diff::parse(&unified));
        state.set_active_review(Some(GeneratedReview {
            summary: "Found one deep-file issue.".into(),
            publishable_body: String::new(),
            verdict_recommendation: VerdictRecommendation::RequestChanges,
            severity: ReviewSeverity::High,
            findings: vec![ReviewFinding {
                id: "f-deep".into(),
                severity: ReviewSeverity::High,
                title: "Deep file bug".into(),
                file_path: "src/module_09.rs".into(),
                line_start: Some(15),
                line_end: Some(15),
                code_snippet: None,
                body: "Check line 15 in module 09.".into(),
                suggested_comment_body: None,
                fix_suggestion: None,
                confidence: 0.95,
                publication: None,
            }],
            inline_comments: Vec::new(),
            raw_output: String::new(),
            model_label: "Claude Code (sonnet)".into(),
            generated_at: String::new(),
            reviewed_head_sha: "9f81d0e44c21a8b".into(),
            diff_was_truncated: false,
            context_mode: None,
            source: None,
        }));
        state.active_tab = WorkspaceTab::Review;

        let mut rt = Runtime::new(state, view::view, (1340.0, 840.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let (btn_x, btn_y) = rt
            .find("diff-preview-jump-f-deep")
            .expect("Open in Changes button should be rendered");
        rt.pointer_move(btn_x, btn_y);
        rt.pointer_down(btn_x, btn_y);
        rt.pointer_up(btn_x, btn_y);
        rt.frame(0.1);
        rt.frame(0.116);
        rt.update(|s, tx| {
            s.drain_pending_diff_jump(tx);
        });
        rt.frame(0.15);
        rt.frame(0.166);

        assert_eq!(rt.state.active_tab, WorkspaceTab::Changes);
        assert_eq!(
            rt.state.diff.visible_file(),
            9,
            "diff should report file 9 as the visible file"
        );
        let (_, y_line) = rt
            .find("df9.n15")
            .expect("target line 15 of file 9 should be mounted");
        assert!(
            (120.0..=600.0).contains(&y_line),
            "target line 15 should be inside viewport, got y={y_line}"
        );
        let (_, y_card) = rt
            .find("ann-finding-f-deep")
            .expect("inline finding card should be mounted");
        assert!(
            (120.0..=840.0).contains(&y_card),
            "inline finding card should be inside viewport, got y={y_card}"
        );
        let (_, y_sticky) = rt
            .find("sticky")
            .expect("sticky header for file 9 should be mounted");
        assert!(
            (100.0..=260.0).contains(&y_sticky),
            "sticky header for file 9 should sit near top of diff viewport, got y={y_sticky}"
        );
        if let Some((_, y0)) = rt.find("copy-path-0") {
            assert!(
                y0 < 100.0,
                "diff should have scrolled past file 0, got y0={y0}"
            );
        }

        // Phase 2: jumping to a collapsed file from Overview expands it and puts its header at top.
        rt.update(|s, _| {
            s.diff.set_collapsed(6, true);
            s.active_tab = WorkspaceTab::Overview;
        });
        rt.frame(0.2);
        rt.frame(0.216);
        rt.update(|s, tx| {
            s.jump_to_file_in_diff("src/module_06.rs", tx);
        });
        rt.frame(0.25);
        rt.frame(0.266);
        rt.update(|s, tx| {
            s.drain_pending_diff_jump(tx);
        });
        rt.frame(0.3);
        rt.frame(0.316);

        assert_eq!(rt.state.active_tab, WorkspaceTab::Changes);
        assert!(
            !rt.state.diff.collapsed(6),
            "jumping to collapsed file 6 should expand it"
        );
        assert_eq!(
            rt.state.diff.visible_file(),
            6,
            "diff should report file 6 as visible after jump_to_file_in_diff"
        );
        let (_, y6) = rt
            .find("copy-path-6")
            .expect("target file 6 header should be mounted and visible");
        assert!(
            (100.0..=320.0).contains(&y6),
            "target file 6 header should sit near top of diff viewport, got y={y6}"
        );
    }

    #[test]
    fn instruction_editor_modal_uses_wide_width_and_stays_in_viewport() {
        let mut state = AppState::default();
        state.load_demo_scene("settings");
        state.instruction_name_edit = rune::TextEdit::new("PX Casual (Conventional Comments)");
        let long_body = (1..=60)
            .map(|i| {
                format!(
                    "- Regra {i}: mantenha o tom casual e direto nos comentários de review, explicando o cenário concreto e propondo o ajuste."
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        state.instruction_body_edit = rune::TextEdit::new(long_body);
        state.modal = ActiveModal::InstructionEditor { index: Some(0) };

        let mut rt = Runtime::new(state, view::view, (1340.0, 840.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let dialog = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("instruction-editor-dialog"))
            .expect("instruction-editor-dialog should be rendered");
        assert!(
            dialog.rect[2] >= 860.0,
            "instruction editor dialog should use generous width, got w={}",
            dialog.rect[2]
        );
        let (_, name_y) = rt
            .find("modal-inst-name")
            .expect("title input should be mounted");
        assert!(
            (40.0..=300.0).contains(&name_y),
            "title input should stay inside viewport, got y={name_y}"
        );
        let (_, save_y) = rt
            .find("modal-inst-save")
            .expect("Save Instruction button should be mounted");
        assert!(
            (400.0..=820.0).contains(&save_y),
            "Save Instruction button should stay inside viewport, got y={save_y}"
        );
        assert!(
            rt.find("modal-inst-view-mode").is_some(),
            "Source/Read switcher should be mounted"
        );
        assert!(
            rt.find("modal-inst-body").is_some(),
            "Source textarea should be mounted by default"
        );
        assert!(rt.find("modal-inst-read-scroll").is_none());

        // Switch to Read view and verify rendered Markdown preview stays inside viewport.
        rt.update(|s, _| s.instruction_editor_read_mode = true);
        rt.frame(0.1);
        rt.frame(0.116);
        assert!(
            rt.find("modal-inst-read-scroll").is_some(),
            "Read scroll container should be mounted in Read mode"
        );
        assert!(
            rt.find("modal-inst-read-md").is_some(),
            "Rendered Markdown view should be mounted in Read mode"
        );
        assert!(
            rt.find("modal-inst-body").is_none(),
            "Source textarea should be hidden in Read mode"
        );
        let (_, save_y_read) = rt
            .find("modal-inst-save")
            .expect("Save Instruction button should remain mounted in Read mode");
        assert!(
            (400.0..=820.0).contains(&save_y_read),
            "Save Instruction button should stay inside viewport in Read mode, got y={save_y_read}"
        );

        // Switch back to Source view and confirm edits are preserved.
        rt.update(|s, _| s.instruction_editor_read_mode = false);
        rt.frame(0.2);
        rt.frame(0.216);
        assert!(rt.find("modal-inst-body").is_some());
        assert!(rt.state.instruction_body_edit.text.contains("Regra 60"));
    }

    #[test]
    fn instruction_select_anchors_to_trigger_and_error_log_stays_in_sidebar() {
        use crate::model::{CustomInstruction, ErrorLogEntry};

        let mut state = AppState::default();
        state.load_demo_scene("review");
        state.settings.custom_instructions = vec![
            CustomInstruction {
                id: "px-casual".into(),
                name: "PX Casual (Conventional Comments)".into(),
                content: "Keep comments casual.".into(),
            },
            CustomInstruction {
                id: "default".into(),
                name: "Default".into(),
                content: String::new(),
            },
        ];
        state.sync_selected_instruction();
        state.error_log = vec![
            ErrorLogEntry {
                id: 1,
                context: "Review".into(),
                message: "Model not found".into(),
                timestamp: "2026-12-01T15:00:00Z".into(),
            },
            ErrorLogEntry {
                id: 2,
                context: "Review".into(),
                message: "Timed out".into(),
                timestamp: "2026-12-01T15:01:00Z".into(),
            },
        ];

        let mut rt = Runtime::new(state, view::view, (1340.0, 840.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let trigger = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("instruction-select-trigger"))
            .expect("instruction-select-trigger key must be preserved for popup anchoring");
        let error_row = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("open-error-log"))
            .expect("open-error-log row should be mounted inside sidebar footer");
        assert!(
            error_row.rect[0] + error_row.rect[2] <= rt.state.sidebar.width() + 2.0,
            "Error Log row must stay inside sidebar bounds (right={} > sidebar={})",
            error_row.rect[0] + error_row.rect[2],
            rt.state.sidebar.width()
        );

        rt.update(|s, _| s.instruction_select_open = true);
        rt.frame(0.1);
        rt.frame(0.116);

        let popup = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("instruction-select-content"))
            .expect("instruction-select-content popup should mount when open");
        assert!(
            popup.rect[0] >= trigger.rect[0] - 16.0,
            "instruction popup should anchor near trigger x={}, got x={}",
            trigger.rect[0],
            popup.rect[0]
        );
        assert!(
            popup.rect[1] >= trigger.rect[1],
            "instruction popup should open below trigger y={}, got y={}",
            trigger.rect[1],
            popup.rect[1]
        );
    }
}
