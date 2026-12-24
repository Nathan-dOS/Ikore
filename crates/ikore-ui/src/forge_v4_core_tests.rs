//! The Forge on a real core in a temporary folder: features and tasks read from the database, a
//! feature that changes wave past the limit, a proof that is asked for, a delivery closed with a
//! reason, and a creation that is refused without an agent.
//!
//! The worker is stopped first and there is no CLI: nothing here can call a model.

use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use ikore_core::feature_forge::{FeatureForgeService, FeatureState, Wave};
use ikore_core::persistence_service::EnsureProjectForWorkspaceRequest;
use ikore_core::workspace_service::OpenWorkspaceRequest;
use ikore_test_support::CoreTestHarness;
use ikore_test_support::approved_feature::ApprovedFeature;

use crate::app_model::{AppModel, AppView};
use crate::forge_v4::acts::Act;
use crate::forge_v4::desk::Column;
use crate::forge_v4::{Look, Place};
use crate::motion::MotionTestGuard;

fn wait(
    model: &Entity<AppModel>,
    visual: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&AppModel, &gpui::App) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        visual.run_until_parked();
        if model.read_with(visual, |model, cx| done(model, cx)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out: {what} ({:?})",
            model.read_with(visual, |model, _| model.forge_v4.error.clone())
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn act(model: &Entity<AppModel>, visual: &mut VisualTestContext, act: Act) {
    model.update(visual, |model, cx| model.do_in_forge(act, cx));
    wait(model, visual, "the act ends", |model, _| {
        model.forge_v4.busy.is_none()
    });
}

#[gpui::test]
fn the_board_writes_what_the_developer_does_in_the_database(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(true));
    cx.update(crate::shell::register_navigation_keybindings);
    let harness = CoreTestHarness::new();
    let core = harness.core();
    let handle = core.runtime_handle().clone();
    handle.block_on(core.shutdown());
    let _entered = handle.enter();
    let persistence = core.persistence().clone();
    let path = harness.workspace_dir().to_string_lossy().into();
    let opened = core.open_workspace(OpenWorkspaceRequest { path }).unwrap();
    let made = persistence.ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
        workspace_path: opened.root_path,
        preferred_name: Some("ikore".into()),
    });
    let project = made.unwrap().project.id;
    for (id, title, wave, state, tasks) in [
        (
            "zoom",
            "Canvas zoom",
            Some("current"),
            "ready_for_review",
            &[("Zoom", true)],
        ),
        (
            "one",
            "One",
            Some("current"),
            "planned",
            &[("First", false)],
        ),
        (
            "two",
            "Two",
            Some("current"),
            "planned",
            &[("Second", false)],
        ),
        (
            "log",
            "Log format",
            Some("next"),
            "planned",
            &[("Schema", false)],
        ),
    ] {
        ApprovedFeature {
            project: &project,
            id,
            title,
            wave,
            state,
            criteria: &["It works.", "It is fast."],
            tasks,
        }
        .insert(&harness);
    }
    let session = serde_json::json!({
        "projectId": project,
        "workspaceRoot": harness.workspace_dir(),
        "workspaceViewMode": "editor",
        "activeView": "forge",
        "tabs": [],
    });
    persistence
        .save_ui_session(serde_json::from_value(session).unwrap())
        .unwrap();

    let (model, visual) = cx.add_window_view(|_, cx| AppModel::new(core, cx));
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    let id = project.clone();
    wait(&model, visual, "the project opens", move |model, cx| {
        model.open_project_id(cx).as_deref() == Some(id.as_str())
    });
    // Another screen asks for a feature before the Forge was ever read.
    model.update(visual, |model, cx| model.show_in_forge("zoom", cx));
    wait(&model, visual, "the page opens", |model, _| {
        model.forge_v4.place == Place::Feature("zoom".into())
    });
    let forge = FeatureForgeService::new(persistence.clone());
    let stored = |id: &str| {
        let snapshot = forge.snapshot(&project).unwrap();
        let found = snapshot.features.into_iter().find(|f| f.id == id);
        found.unwrap()
    };

    // The proof that is missing becomes a ready task of the feature.
    act(
        &model,
        visual,
        Act::Evidence {
            feature: "zoom".into(),
            revision: stored("zoom").revision,
            criterion: "zoom-c1".into(),
        },
    );
    model.read_with(visual, |model, _| {
        let card = model.forge_v4.desk.card("zoom").unwrap();
        assert!(card.criteria[1].asked, "{:?}", model.forge_v4.error);
        assert_eq!(card.total, 2);
    });

    // A full Now takes one more, and the core holds only its start.
    act(
        &model,
        visual,
        Act::Place {
            feature: "log".into(),
            wave: Some(Wave::Current),
            before: Some("one".into()),
        },
    );
    assert_eq!(stored("log").wave, Some(Wave::Current));
    model.read_with(visual, |model, _| {
        let desk = &model.forge_v4.desk;
        assert_eq!((desk.in_now(), desk.limit), (4, 3));
        let order: Vec<&str> = desk.column(Column::Now).map(|c| c.id.as_str()).collect();
        assert_eq!(order, ["log", "one", "two", "zoom"]);
        assert!(desk.past_the_limit("two") && !desk.past_the_limit("log"));
    });
    act(
        &model,
        visual,
        Act::Implement {
            title: "Two".into(),
            tasks: vec![("two-t0".into(), 1)],
            entering: Vec::new(),
        },
    );
    model.read_with(visual, |model, _| {
        assert!(model.forge_v4.error.is_some(), "it does not start");
        assert_eq!(model.active_view(), AppView::Forge);
    });
    act(&model, visual, Act::SetLimit(4));
    model.read_with(visual, |model, _| {
        assert!(!model.forge_v4.desk.past_the_limit("two"));
    });

    // Closed with a reason, that stays with the delivery and frees its place.
    act(
        &model,
        visual,
        Act::Complete {
            feature: "zoom".into(),
            revision: stored("zoom").revision,
            reason: Some(("Checked by hand.".into(), vec!["zoom-c1".into()])),
        },
    );
    let after = stored("zoom");
    model.read_with(visual, |model, _| {
        let state = &model.forge_v4;
        assert_eq!(after.state, FeatureState::Done, "{:?}", state.error);
        let card = state.desk.card("zoom").unwrap();
        let reason = card.delivered.as_ref().and_then(|(_, why)| why.clone());
        assert_eq!(reason.as_deref(), Some("Checked by hand."));
        assert_eq!(
            (&state.place, state.look),
            (&Place::Deliveries, Look::Board)
        );
    });

    // Without a CLI no creation begins, and the words are not lost.
    model.update(visual, |model, cx| {
        model.begin_feature(Some(("Export as CSV".into(), None)), None, cx);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("forge-no-agent").is_some());
    model.update(visual, |model, cx| model.send_to_amber(cx));
    visual.run_until_parked();
    model.read_with(visual, |model, cx| {
        assert!(model.forge_v4.journey.creation.is_none());
        let composer = model.forge_v4.composer.as_ref().unwrap();
        assert_eq!(composer.read(cx).value(), "Export as CSV");
    });
    assert_eq!(forge.snapshot(&project).unwrap().features.len(), 4);
    // A closing app waits for its last write, and a test cannot: the window closes before.
    drop(model);
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}
