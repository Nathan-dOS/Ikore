//! Feature 28 Sublayer 4A integration, UI, and boundary tests (`01-4A` §6).
//!
//! Validates:
//! - Dark/Light theme switching & token adaptation (`4.6.3`)
//! - Learning anchor screen (`F28-C4-D06`, no Productivity/Spending tabs)
//! - Top breadcrumb line (`N304`, `N211`, `N238`) with `"Back to Home"` & `"Show panel"`
//! - `Ctrl+K` Command Palette (`OV12`), `Ctrl+J` Next that needs you (`N180`), `g`+letter chords
//! - `Esc` priority chain (menus → palette → Home reverse zoom → read-only branch)
//! - `N195` zero parenthetical shortcuts on flow actions
//! - `shell-single-page` offline benchmark fixture (`ADR-039`)

use gpui::{AppContext as _, TestAppContext, px, size};

use crate::app_model::{AppModel, AppView};
use crate::motion::MotionTestGuard;
use crate::shell_commands::{PageTransitionKind, UiCommand};
use crate::theme::{self, ThemeMode, ThemeTestGuard};

#[gpui::test]
fn theme_and_reduced_motion_toggle_through_settings_and_commands(cx: &mut TestAppContext) {
    let _theme_guard = ThemeTestGuard::new();
    let _motion_guard = MotionTestGuard::new();
    theme::set_mode(ThemeMode::Dark);
    crate::motion::set_qa_motion_override(None);
    crate::motion::set_app_reduced_motion(false);
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    visual.run_until_parked();

    let dark_canvas = theme::canvas();
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            m.dispatch_ui_command(UiCommand::SetTheme(ThemeMode::Light), "test-4a", window, cx);
        });
    });
    visual.run_until_parked();
    assert_eq!(theme::mode(), ThemeMode::Light);
    assert_ne!(theme::canvas(), dark_canvas);

    // Switch back to Dark and toggle reduced motion.
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            m.dispatch_ui_command(UiCommand::ToggleTheme, "test-4a", window, cx);
            m.dispatch_ui_command(UiCommand::SetReducedMotion(true), "test-4a", window, cx);
        });
    });
    visual.run_until_parked();
    assert_eq!(theme::mode(), ThemeMode::Dark);
    assert!(crate::motion::reduced_motion());
}

#[gpui::test]
fn learning_anchor_renders_honestly_and_navigates_to_pipelines(cx: &mut TestAppContext) {
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    visual.run_until_parked();

    let nav_bounds = visual.debug_bounds("rail-nav-learning").unwrap();
    visual.simulate_click(nav_bounds.center(), gpui::Modifiers::default());
    visual.run_until_parked();
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Learning
    );
    assert!(visual.debug_bounds("learning-panel").is_some());
    assert!(visual.debug_bounds("info:learning-anchor").is_some());
    assert!(visual.debug_bounds("shell-topline").is_some());

    let btn = visual.debug_bounds("learning-open-pipelines").unwrap();
    visual.simulate_click(btn.center(), gpui::Modifiers::default());
    visual.run_until_parked();
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Agents
    );
}

#[gpui::test]
fn ctrl_k_palette_and_escape_priority_chain_work_end_to_end(cx: &mut TestAppContext) {
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.update(|_, cx| crate::shell::register_navigation_keybindings(cx));
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    visual.run_until_parked();

    // Navigate from Home card into Pipelines (`N238`) -> "Back to Home" pill appears on top line.
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            m.select_view(AppView::Home, cx);
            m.dispatch_ui_command(
                UiCommand::NavigateFromHome(AppView::Agents),
                "home-card",
                window,
                cx,
            );
            m.set_inspected_branch(Some("feat/other".into()), cx);
        });
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("topline-back-home").is_some());
    assert!(visual.debug_bounds("topline-branch").is_some());

    // Open Ctrl+K palette.
    visual.simulate_keystrokes("ctrl-k");
    visual.run_until_parked();
    assert!(model.read_with(visual, |m, _| m.command_palette.open));
    assert!(visual.debug_bounds("command-palette").is_some());

    // Esc #1 closes palette (higher priority than Home reverse zoom).
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(!model.read_with(visual, |m, _| m.command_palette.open));
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Agents
    );

    // Esc #2 triggers Home reverse zoom (`N238`).
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Home
    );

    // Esc #3 exits read-only inspected branch.
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(model.read_with(visual, |m, _| m.inspected_branch.is_none()));
}

#[gpui::test]
fn ctrl_j_jumps_to_next_item_needing_attention_n180(cx: &mut TestAppContext) {
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.update(|_, cx| crate::shell::register_navigation_keybindings(cx));
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    model.update(visual, |m, cx| {
        m.select_view(AppView::Logs, cx);
        m.pulsations.update(cx, |p, _| {
            p.awaiting_hitl = 1;
            p.hitl_checkpoints
                .push(ikore_core::persistence_service::HitlCheckpoint {
                    pulsation_id: p.pulsations[0].id.clone(),
                    checkpoint_id: "cp-needs".into(),
                    state_version: 1,
                });
        });
        cx.notify();
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("header-needs-you").is_some());

    visual.simulate_keystrokes("ctrl-j");
    visual.run_until_parked();
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Pulsations
    );
    assert_eq!(
        model.read_with(visual, |m, cx| m.pulsations.read(cx).detail_section),
        crate::pulsations::PulsationDetailSection::Review
    );
}

#[gpui::test]
fn g_chords_navigate_views_and_record_command_receipts(cx: &mut TestAppContext) {
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.update(|_, cx| crate::shell::register_navigation_keybindings(cx));
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    visual.run_until_parked();

    visual.simulate_keystrokes("g");
    visual.simulate_keystrokes("e");
    visual.run_until_parked();
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Learning
    );
    assert!(model.read_with(visual, |m, _| {
        m.command_history
            .iter()
            .any(|r| r.command_name == "shell.navigate" && r.source == "g-chord" && r.ok)
    }));
}

#[gpui::test]
fn flow_next_steps_contain_no_parenthetical_shortcuts_n195(cx: &mut TestAppContext) {
    let model = cx.new(crate::layout_tests::fixture);
    model.update(cx, |m, cx| {
        m.select_view(AppView::Pulsations, cx);
        m.pulsations.update(cx, |p, _| {
            p.detail_section = crate::pulsations::PulsationDetailSection::Review;
            p.pulsations[0].status = ikore_core::persistence_service::PulsationStatus::Checkpoint;
            p.hitl_checkpoints
                .push(ikore_core::persistence_service::HitlCheckpoint {
                    pulsation_id: p.pulsations[0].id.clone(),
                    checkpoint_id: "cp-1".into(),
                    state_version: 1,
                });
        });
    });
    model.read_with(cx, |m, cx| {
        let steps = crate::flow::next_steps(m, cx);
        assert!(!steps.is_empty());
        for step in steps {
            assert!(
                !step.label.contains("(Enter)")
                    && !step.label.contains("(R)")
                    && !step.label.contains("(D)"),
                "N195 violation in step label: {}",
                step.label
            );
        }
    });
}

#[gpui::test]
fn shell_single_page_benchmark_fixture_seeds_3_projects_15_executions(cx: &mut TestAppContext) {
    let model = cx.new(AppModel::new_for_test);
    model.update(cx, |m, cx| {
        assert_eq!(crate::performance_shell::apply(m, 0, cx), 3);
        assert_eq!(m.projects_sidebar.projects.len(), 3);
        let total_execs: usize = m
            .projects_sidebar
            .projects
            .iter()
            .map(|p| p.sessions.len())
            .sum();
        assert_eq!(total_execs, 15);
        assert_eq!(crate::performance_shell::apply(m, 15, cx), 3);
    });
}

#[gpui::test]
fn ctrl_k_palette_live_filters_on_typing(cx: &mut TestAppContext) {
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.update(|_, cx| {
        crate::shell::register_navigation_keybindings(cx);
        crate::text_input::register_text_input_keybindings(cx);
    });
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    visual.run_until_parked();

    visual.simulate_keystrokes("ctrl-k");
    visual.run_until_parked();
    let learning_before = visual
        .debug_bounds("palette-item:screen:learning")
        .expect("Learning row renders in unfiltered palette");
    assert!(visual.debug_bounds("palette-item:screen:forge").is_some());

    // Typing "learn" filters results live and re-renders the list without any extra trigger.
    visual.simulate_input("learn");
    visual.run_until_parked();
    assert_eq!(
        model.read_with(visual, |m, cx| m
            .command_palette
            .input
            .read(cx)
            .value()
            .to_string()),
        "learn"
    );
    let filtered_ids: Vec<String> = model.read_with(visual, |m, cx| {
        m.palette_results(cx).into_iter().map(|i| i.id).collect()
    });
    assert_eq!(
        filtered_ids.first().map(String::as_str),
        Some("screen:learning")
    );
    assert!(!filtered_ids.iter().any(|id| id == "screen:forge"));
    let learning_after = visual
        .debug_bounds("palette-item:screen:learning")
        .expect("Learning row remains rendered after live filter");
    assert!(
        learning_after.origin.y < learning_before.origin.y,
        "live filter must re-render and move Learning to top (before={}, after={})",
        f32::from(learning_before.origin.y),
        f32::from(learning_after.origin.y),
    );

    // Pressing Enter runs the top filtered match and closes the palette.
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert!(!model.read_with(visual, |m, _| m.command_palette.open));
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Learning
    );
}

#[gpui::test]
fn rail_home_uses_elevator_while_escape_uses_reverse_zoom_n238(cx: &mut TestAppContext) {
    let _motion_guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(false));
    crate::motion::set_app_reduced_motion(false);
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    visual.run_until_parked();

    // Enter Pipelines from Home -> `entered_from_home == true`.
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            m.select_view(AppView::Home, cx);
            m.dispatch_ui_command(
                UiCommand::NavigateFromHome(AppView::Agents),
                "home-card",
                window,
                cx,
            );
        });
    });
    visual.run_until_parked();

    // Clicking Home directly in the rail uses peer elevator (`RailSlide`), NOT reverse zoom (`N238`).
    let home_btn = visual.debug_bounds("rail-nav-home").unwrap();
    visual.simulate_click(home_btn.center(), gpui::Modifiers::default());
    visual.run_until_parked();
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Home
    );
    assert!(matches!(
        model.read_with(visual, |m, _| m
            .shell_motion
            .active_transition
            .map(|(k, _)| k)),
        Some(PageTransitionKind::RailSlide { to_index: 0, .. })
    ));

    // Re-enter Pipelines from Home and press Esc -> uses reverse zoom (`HomeZoomOut`).
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            m.dispatch_ui_command(
                UiCommand::NavigateFromHome(AppView::Agents),
                "home-card",
                window,
                cx,
            );
        });
    });
    visual.run_until_parked();
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Home
    );
    assert!(matches!(
        model.read_with(visual, |m, _| m
            .shell_motion
            .active_transition
            .map(|(k, _)| k)),
        Some(PageTransitionKind::HomeZoomOut)
    ));
}

#[gpui::test]
fn apply_restored_session_clears_stale_inspected_branch_and_restores_place_uf8(
    cx: &mut TestAppContext,
) {
    let model = cx.new(crate::layout_tests::fixture);
    model.update(cx, |m, cx| {
        m.set_inspected_branch(Some("feat/stale-branch".into()), cx);
        m.agents.update(cx, |a, _| {
            a.selected_pipeline = Some("pipe-beta".into());
        });
        m.capture_current_project_place(cx);
        let project_id = m
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .expect("fixture has project_id")
            .to_string();
        // Save a distinct place for `proj-next` with no inspected branch.
        m.project_places.insert(
            "proj-next".into(),
            crate::shell_commands::ProjectPlaceState {
                active_view: AppView::Learning.id().into(),
                inspected_branch: None,
                selected_execution_id: None,
                selected_pipeline_id: Some("pipe-gamma".into()),
                canvas_zoom: None,
                canvas_pan: None,
                work_panel_tab: Some("history".into()),
                work_panel_collapsed: true,
                terminal_scroll: None,
            },
        );
        assert_ne!(project_id, "proj-next");

        m.apply_restored_session(
            crate::app_model::RestoredSession {
                project_id: "proj-next".into(),
                root_path: "/tmp/proj-next".into(),
                tree: Vec::new(),
                session: None,
                tabs: Vec::new(),
                notice: None,
                brownfield_status: None,
            },
            cx,
        );
        assert!(m.inspected_branch.is_none());
        assert_eq!(
            m.agents.read(cx).selected_pipeline.as_deref(),
            Some("pipe-gamma")
        );
        assert_eq!(m.work_panel.tab, crate::work_panel::WorkPanelTab::History);
        assert!(m.navigation.read(cx).context_rail_collapsed);
    });
}
