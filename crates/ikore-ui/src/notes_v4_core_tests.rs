//! Notes on a real core in a temporary folder, with two projects: a capture typed in the box is
//! stored, redacted, before the Scribe is asked anything; the wall shows both projects; a mark
//! reaches the database; "Start a feature" opens the journey of the Forge with the note's text.
//!
//! The Scribe and the Forge's agents are set to a custom command line, which the host refuses
//! before starting any process: nothing here can call a model.

use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use ikore_core::companion_notes::{CompanionNotesService, NoteStatus};
use ikore_core::persistence_service::EnsureProjectForWorkspaceRequest;
use ikore_core::workspace_service::OpenWorkspaceRequest;
use ikore_test_support::{CoreTestHarness, notes_fixture};

use crate::app_model::{AppModel, AppView};
use crate::motion::MotionTestGuard;
use crate::notes_v4::NotesAction;

fn wait(
    model: &Entity<AppModel>,
    visual: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&AppModel, &gpui::App) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        visual.run_until_parked();
        if model.read_with(visual, |model, cx| done(model, cx)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out: {what} ({:?})",
            model.read_with(visual, |model, _| model.notes.error.clone())
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn a_typed_capture_is_kept_first_and_the_wall_is_of_every_project(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(true));
    cx.update(crate::shell::register_navigation_keybindings);
    cx.update(crate::text_input::register_text_input_keybindings);
    // The app waits for the core's own threads when it quits.
    cx.executor().allow_parking();
    let harness = CoreTestHarness::new();
    let core = harness.core();
    let handle = core.runtime_handle().clone();
    let _entered = handle.enter();
    let persistence = core.persistence().clone();
    let other_folder = harness.data_dir().join("shop");
    std::fs::create_dir_all(&other_folder).unwrap();
    let project = |path: &std::path::Path, name: &str| {
        let path = path.to_string_lossy().into();
        let opened = core.open_workspace(OpenWorkspaceRequest { path }).unwrap();
        persistence
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: opened.root_path,
                preferred_name: Some(name.into()),
            })
            .unwrap()
            .project
    };
    let shop = project(&other_folder, "shop");
    let own = project(harness.workspace_dir(), "ikore");
    for project in [&own.id, &shop.id] {
        notes_fixture::refuse_models(&harness, project);
    }
    notes_fixture::ready_note(&harness, &shop.id, "from-shop", "Checkout still on v1");
    let session = serde_json::json!({
        "projectId": own.id,
        "workspaceRoot": own.workspace_path,
        "workspaceViewMode": "editor",
        "activeView": "notes",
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
    model.update(visual, |model, cx| {
        model.refresh_projects_sidebar(cx);
        model.select_view(AppView::Notes, cx);
    });
    wait(
        &model,
        visual,
        "the notes of every project are read",
        |model, _| {
            model.notes.loaded
                && model.projects_sidebar.projects.len() == 2
                && model.notes.note("from-shop").is_some()
        },
    );
    assert_eq!(
        model.read_with(visual, |m, _| m.notes.new_notes().len()),
        1,
        "the note of the other project is on the wall"
    );

    // A first reading that fails says so, and `Try again` reads them.
    notes_fixture::readable(&harness, false);
    model.update(visual, |model, cx| {
        model.notes.loaded = false;
        model.notes.snapshot = Default::default();
        model.refresh_notes(cx);
    });
    wait(&model, visual, "the reading fails", |model, _| {
        model.notes.error.is_some()
    });
    assert!(visual.debug_bounds("notes-unread").is_some());
    notes_fixture::readable(&harness, true);
    let again = visual.debug_bounds("notes-read-again").expect("a way");
    visual.simulate_click(again.center(), gpui::Modifiers::default());
    wait(&model, visual, "they are read again", |model, _| {
        model.notes.error.is_none() && model.notes.note("from-shop").is_some()
    });

    // Typed in the box: kept and redacted before the Scribe, which then refuses the command.
    let token = "ghp_0123456789abcdefghijklmnopqrstuvwxyz";
    model.update(visual, |model, cx| {
        model.notes.capture.clone().update(cx, |input, cx| {
            input.set_value(format!("save button gone GITHUB_TOKEN={token}"), cx);
        });
        model.notes_action(NotesAction::Capture, cx);
    });
    wait(
        &model,
        visual,
        "the capture is stored and answered",
        |model, _| {
            model.notes.snapshot.notes.iter().any(|note| {
                note.raw_input.starts_with("save button") && note.status == NoteStatus::Failed
            })
        },
    );
    let captured = model.read_with(visual, |m, _| {
        m.notes
            .snapshot
            .notes
            .iter()
            .find(|note| note.raw_input.starts_with("save button"))
            .cloned()
            .unwrap()
    });
    assert!(
        !captured.raw_input.contains(token),
        "{}",
        captured.raw_input
    );
    assert_eq!(captured.project_id, own.id);
    assert!(captured.is_new);
    let stored = CompanionNotesService::new(persistence.clone())
        .get(&own.id, &captured.id)
        .unwrap();
    assert_eq!(stored.raw_input, captured.raw_input);
    assert_eq!(
        model.read_with(visual, |m, cx| m.notes.capture.read(cx).value().to_owned()),
        "",
        "the box is ready for the next idea"
    );

    // A mark reaches the database, and one asked while it is on its way is not dropped.
    model.update(visual, |model, cx| {
        model.notes_action(NotesAction::Pin("from-shop".into()), cx);
        model.notes_action(NotesAction::Archive(captured.id.clone()), cx);
    });
    let archived = captured.id.clone();
    wait(&model, visual, "both marks are kept", move |model, _| {
        model
            .notes
            .note("from-shop")
            .is_some_and(|note| note.pinned)
            && model
                .notes
                .note(&archived)
                .is_some_and(|note| note.archived)
    });
    assert!(
        CompanionNotesService::new(persistence.clone())
            .get(&shop.id, "from-shop")
            .unwrap()
            .pinned
    );

    // "Start a feature" of a note of another project opens it and the journey with its words.
    model.update(visual, |model, cx| {
        model.notes_action(NotesAction::StartFeature("from-shop".into()), cx);
    });
    let shop_id = shop.id.clone();
    wait(
        &model,
        visual,
        "the journey of the other project",
        move |model, cx| {
            model.open_project_id(cx).as_deref() == Some(shop_id.as_str())
                && model.active_view() == AppView::Forge
                && model.forge_v4.journey.note.as_deref() == Some("from-shop")
        },
    );
    let written = model.read_with(visual, |m, cx| {
        m.forge_v4
            .composer
            .as_ref()
            .map(|input| input.read(cx).value().to_owned())
            .unwrap_or_default()
    });
    assert!(written.starts_with("Checkout still on v1"), "{written}");

    // The window goes before the test ends: at quit the app would save the session on the
    // core's threads, which the test executor cannot wait for.
    visual.update(|window, _| window.remove_window());
    drop(model);
    visual.run_until_parked();
}
