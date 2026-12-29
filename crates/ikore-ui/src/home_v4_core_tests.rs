//! The Home on a real core in a temporary folder, with two projects: where the app opens, what
//! it reads of both, an answer that reaches the database and a run that opens its own project.
//!
//! The worker is stopped first and the pipelines have no provider: nothing here can call a model.

use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use ikore_core::persistence_service::EnsureProjectForWorkspaceRequest;
use ikore_core::workspace_service::OpenWorkspaceRequest;
use ikore_test_support::CoreTestHarness;
use ikore_test_support::waiting_checkpoint::{WaitingCheckpoint, Write};

use crate::app_model::{AppModel, AppView};
use crate::home_v4::queue_key;
use crate::motion::MotionTestGuard;
use crate::pulsations_v4::Level;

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
            "timed out: {what} ({})",
            model.read_with(visual, |model, _| model.status().clone())
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn click(visual: &mut VisualTestContext, selector: String) {
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    let place = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not on screen"));
    visual.simulate_click(place.center(), gpui::Modifiers::default());
    visual.run_until_parked();
}

#[gpui::test]
fn the_app_opens_on_the_home_with_every_project_and_goes_to_any_of_them(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(true));
    cx.update(crate::shell::register_navigation_keybindings);
    let harness = CoreTestHarness::new();
    let core = harness.core();
    let handle = core.runtime_handle().clone();
    handle.block_on(core.shutdown());
    let _entered = handle.enter();
    let persistence = core.persistence().clone();
    let shop_folder = harness.data_dir().join("shop");
    std::fs::create_dir_all(shop_folder.join(".git")).unwrap();
    std::fs::write(shop_folder.join(".git/HEAD"), "ref: refs/heads/develop\n").unwrap();
    let project = |path: &std::path::Path, name: &str| {
        // By the path the app knows a folder by, once it opened it.
        let path = path.to_string_lossy().into();
        let opened = core.open_workspace(OpenWorkspaceRequest { path }).unwrap();
        let request = EnsureProjectForWorkspaceRequest {
            workspace_path: opened.root_path,
            preferred_name: Some(name.into()),
        };
        let made = persistence.ensure_project_for_workspace(request).unwrap();
        made.project
    };
    let shop = project(&shop_folder, "shop");
    let own = project(harness.workspace_dir(), "ikore");
    for (project, run, kind, question) in [
        (&shop.id, "login", "agent_review", None),
        (
            &own.id,
            "asks",
            "question",
            Some(serde_json::json!({
                "prompt": "Change the contract now?",
                "options": [{"label": "Wait", "recommended": true}, {"label": "Now"}],
            })),
        ),
    ] {
        WaitingCheckpoint {
            project,
            run,
            kind,
            question,
            writes: &[Write {
                agent: Some("Cobre"),
                path: "src/login.rs",
                before: Some("a\n"),
                after: Some("b\n"),
            }],
            since: "2026-12-22T10:00:00Z",
        }
        .insert(&harness);
    }
    // The app was left in the Logs of `ikore`.
    let session = serde_json::json!({
        "projectId": own.id,
        "workspaceRoot": own.workspace_path,
        "workspaceViewMode": "editor",
        "activeView": "logs",
        "tabs": [],
    });
    persistence
        .save_ui_session(serde_json::from_value(session).unwrap())
        .unwrap();

    let (model, visual) = cx.add_window_view(|_, cx| AppModel::new(core, cx));
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    let id = own.id.clone();
    wait(&model, visual, "the project opens", move |model, cx| {
        model.open_project_id(cx).as_deref() == Some(id.as_str())
    });
    model.read_with(visual, |model, _| {
        assert_eq!(model.active_view(), AppView::Home, "`N234`");
        let place = model.home_v4.place.as_ref();
        assert_eq!(place.map(|place| place.view), Some(AppView::Logs), "`UF8`");
        assert!(!model.projects_sidebar.open, "the Home has every project");
    });
    model.update(visual, |model, cx| {
        model.refresh_needs_you(cx);
        model.refresh_projects_sidebar(cx);
        model.refresh_home(cx);
    });
    wait(&model, visual, "every project is read", |model, _| {
        model.home_v4.projects.len() == 2
            && model.needs_you.count() == 2
            && model.projects_sidebar.projects.len() == 2
    });
    model.read_with(visual, |model, _| {
        let shop = model
            .home_v4
            .projects
            .iter()
            .find(|project| project.name == "shop")
            .unwrap();
        assert_eq!(shop.branch.as_deref(), Some("develop"));
        assert_eq!(shop.now(), [0, 1, 0]);
    });

    // An answer from the Home is the same command as from the card, and it is written down.
    click(visual, queue_key("checkpoint:asks-cp"));
    click(visual, "need-option:checkpoint:asks-cp:0".into());
    wait(&model, visual, "the answer goes", |model, _| {
        model.needs_you.count() == 1
    });
    let answered = persistence.pipeline_checkpoint("asks-cp").unwrap().unwrap();
    assert_eq!(answered.state, "answered");
    let kept = persistence.get_ui_preference("ui.home.visit").unwrap();
    assert!(kept.unwrap().contains("Answered “Wait” · ikore"));

    // It is written down from time to time, and not only on the way out (`R75`).
    let kept_at = || {
        let kept = persistence.get_ui_preference("ui.home.visit").unwrap();
        let kept: serde_json::Value = serde_json::from_str(&kept.unwrap()).unwrap();
        kept["seenAt"].as_i64().unwrap()
    };
    model.update(visual, |model, cx| {
        let start = model.home_v4.now();
        for step in 1..=20 {
            model.home_v4.fixed_now = Some(start + step * 5_000);
            model.open_home(cx);
        }
        assert!(kept_at() >= start + 55_000);
        model.home_v4.fixed_now = None;
    });

    // Its folder is gone: the Home stays, and nothing jumps when it opens later.
    let away = harness.data_dir().join("away");
    std::fs::rename(&shop_folder, &away).unwrap();
    model.update(visual, |model, cx| model.dismiss_header_notice(cx));
    visual.run_until_parked();
    click(visual, "home-see-pulsations".into());
    wait(&model, visual, "the project fails", |model, _| {
        model.home_v4.pending.is_none()
    });
    model.read_with(visual, |model, cx| {
        assert_eq!(model.active_view(), AppView::Home);
        assert!(model.home_v4.trip.is_none() && model.home_v4.came.is_none());
        assert_eq!(model.open_project_id(cx).as_deref(), Some(&*own.id));
    });
    std::fs::rename(&away, &shop_folder).unwrap();

    // The run of `shop` opens `shop`, inside the run, with one way back.
    // The notice of a folder just opened hangs over the panel until it is read.
    model.update(visual, |model, cx| model.dismiss_header_notice(cx));
    visual.run_until_parked();
    click(visual, "home-see-pulsations".into());
    let there = shop.id.clone();
    wait(
        &model,
        visual,
        "the other project opens",
        move |model, cx| {
            model.open_project_id(cx).as_deref() == Some(there.as_str())
                && model.active_view() == AppView::Pulsations
        },
    );
    wait(&model, visual, "the run opens", |model, _| {
        model.pulsations_v4.level == Level::Inside("login".into())
    });
    assert!(model.read_with(visual, |model, _| {
        model.shell_motion.entered_from_home && model.visit.is_none()
    }));
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    model.read_with(visual, |model, cx| {
        assert_eq!(model.active_view(), AppView::Home);
        assert_eq!(
            model.open_project_id(cx).as_deref(),
            Some(&*shop.id),
            "`QH8`"
        );
        assert_eq!(model.home_v4.projects.len(), 2);
    });
    // A closing app waits for its last write, and a test cannot: the window closes before.
    drop(model);
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}

/// The app opens on the Home and starts to read the database. What comes back after the
/// demonstration took the screen is of another place, and must not empty it.
#[gpui::test]
fn a_reading_on_its_way_does_not_empty_the_demonstration(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(true));
    let harness = CoreTestHarness::new();
    let core = harness.core();
    let handle = core.runtime_handle().clone();
    handle.block_on(core.shutdown());
    let _entered = handle.enter();
    let (model, visual) = cx.add_window_view(|_, cx| AppModel::new(core, cx));
    wait(&model, visual, "the Home is read", |model, _| {
        model.home_v4.loaded && !model.home_v4.is_reading()
    });
    let shown = model.update(visual, |model, cx| {
        model.home_v4.forget_reading();
        model.refresh_home(cx);
        assert!(model.home_v4.is_reading());
        model.refresh_needs_you(cx);
        model.refresh_projects_sidebar(cx);
        drop(model.detach_core(cx));
        // A task that was let go never answers: there is nothing to wait for.
        assert!(!model.home_v4.is_reading());
        assert!(!model.needs_you.is_reading());
        assert!(!model.projects_sidebar.is_reading());
        model.seed_home_demo(false, cx);
        model.home_v4.projects.len()
    });
    assert!(shown > 1);
    visual.run_until_parked();
    model.read_with(visual, |model, _| {
        assert_eq!(model.home_v4.projects.len(), shown);
    });
    // A closing app waits for its last write, and a test cannot: the window closes before.
    drop(model);
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}
