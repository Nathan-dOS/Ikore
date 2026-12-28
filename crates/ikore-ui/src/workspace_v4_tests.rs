//! The Workspace in a window: every reading, what it refuses, the search and the live lines.

use gpui::{
    Entity, Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, point, px,
    size,
};

use crate::app_model::{AppModel, AppView};
use crate::workspace_v4::demo::{CAMERA, LANES, ZOOM_NOTE};
use crate::workspace_v4::shots::Shot;
use crate::workspace_v4::{FileKey, Group, PanelTab, ROW_HEIGHT};

fn open(cx: &mut TestAppContext, shot: Shot) -> (Entity<AppModel>, &mut VisualTestContext) {
    cx.update(crate::shell::register_navigation_keybindings);
    cx.update(crate::text_input::register_text_input_keybindings);
    let (model, visual) = cx.add_window_view(|_, cx| {
        let mut model = AppModel::new_for_test(cx);
        crate::visual_qa::seed_offline_shell_fixture(&mut model, cx);
        model.set_context_rail_collapsed(false, cx);
        model.open_workspace_shot(shot, cx);
        model
    });
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    visual.run_until_parked();
    model.update_in(visual, |model, window, cx| {
        assert!(
            model.place_workspace_shot(shot, window, cx),
            "{} could not be placed",
            shot.id()
        );
    });
    visual.run_until_parked();
    (model, visual)
}

fn leak(selector: impl Into<String>) -> &'static str {
    Box::leak(selector.into().into_boxed_str())
}

fn there(visual: &mut VisualTestContext, selector: impl Into<String>) -> bool {
    visual.debug_bounds(leak(selector)).is_some()
}

fn click(visual: &mut VisualTestContext, selector: impl Into<String>) {
    let selector = leak(selector);
    let place = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not on screen"));
    visual.simulate_click(place.center(), Modifiers::default());
    visual.run_until_parked();
}

fn current(model: &Entity<AppModel>, visual: &mut VisualTestContext) -> Option<String> {
    model.read_with(visual, |m, _| {
        m.workspace_v4.current.as_ref().map(FileKey::id)
    })
}

fn open_path(model: &Entity<AppModel>, visual: &mut VisualTestContext, path: &str) {
    let path = path.to_owned();
    model.update(visual, |m, cx| m.ws_show(path, None, cx));
    visual.run_until_parked();
}

/// The demonstration has a reading of its own for every type (`N210`).
#[gpui::test]
fn every_type_is_read_its_own_way(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    for (path, selector) in [
        ("README.md", "ws-page"),
        (ZOOM_NOTE, "ws-note"),
        (CAMERA, "ws-source"),
        (".github/workflows/ci.yml", "ws-data-tree"),
        ("docs/api/github-checks.yaml", "ws-openapi"),
        ("docs/schemas/test-plan.schema.json", "ws-schema"),
        ("bench/frame-times.csv", "ws-table"),
        (".env", "ws-env"),
        ("notebooks/frame-budget.ipynb", "ws-notebook"),
        (
            ".ikore/drawings/architecture.ikore-canvas.json",
            "ws-drawing",
        ),
        ("assets/screens/canvas-zoom.png", "ws-image"),
        ("assets/brand/logo.svg", "ws-svg"),
        ("captures/vidro-2026-12-03.zip", "ws-archive"),
        ("assets/fonts/CascadiaCode.woff2", "ws-card"),
        ("target/debug/ikore.exe", "ws-card"),
        ("assets/demo/camera-fly.mp4", "ws-video"),
        ("assets/demo/release-notes.mp3", "ws-media"),
        ("docs/onboarding.docx", "ws-page"),
        ("docs/presentation-v4.pptx", "ws-page"),
        ("bench/budget.xlsx", "ws-sheets"),
        ("bench/runs.db", "ws-sheets"),
        ("bench/events.jsonl", "ws-data-tree"),
        ("logs/ikore-2026-12-03.log", "ws-log"),
        ("docs/preview/index.html", "ws-source"),
    ] {
        open_path(&model, visual, path);
        assert_eq!(current(&model, visual).as_deref(), Some(path));
        assert!(there(visual, selector), "{path} is read as {selector}");
    }
}

/// Secrets stay hidden until asked, one at a time, and `#` never prints them (`N210`).
#[gpui::test]
fn environment_values_stay_hidden(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Env);
    assert!(there(visual, "ws-env:ANTHROPIC_API_KEY"));
    assert!(!there(visual, "ws-source"), "never as raw text");
    assert!(!there(visual, "ws-mode:Source"), "no source tab");
    click(visual, "ws-env-show:3");
    assert_eq!(
        model.read_with(visual, |m, _| m.workspace_v4.revealed.clone()),
        [3].into()
    );
    click(visual, "ws-env-show:4");
    assert_eq!(
        model.read_with(visual, |m, _| m.workspace_v4.revealed.clone()),
        [4].into()
    );
    // Leaving the file hides them again.
    open_path(&model, visual, "README.md");
    assert!(model.read_with(visual, |m, _| m.workspace_v4.revealed.is_empty()));
    let search = model.update(visual, |m, cx| m.ws_search_input(cx));
    search.update(visual, |input, cx| input.set_value("#sk-ant", cx));
    visual.run_until_parked();
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(200));
    visual.run_until_parked();
    assert!(model.read_with(visual, |m, _| {
        m.workspace_v4
            .search_hits
            .iter()
            .all(|hit| hit.key.path != ".env")
    }),);
}

/// One field finds files, symbols, text and lines (`R57`).
#[gpui::test]
fn the_top_line_finds_files_symbols_text_and_lines(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    let search = model.update(visual, |m, cx| m.ws_search_input(cx));
    let typed = |visual: &mut VisualTestContext, text: &str| {
        let text = text.to_owned();
        search.update(visual, |input, cx| input.set_value(text, cx));
        visual.run_until_parked();
        visual
            .executor()
            .advance_clock(std::time::Duration::from_millis(200));
        visual.run_until_parked();
    };
    typed(visual, "camera");
    assert!(there(visual, "ws-results"));
    assert_eq!(
        model.read_with(visual, |m, _| m.workspace_v4.search_hits[0]
            .key
            .path
            .clone()),
        CAMERA
    );
    click(visual, "ws-hit:0");
    assert_eq!(current(&model, visual).as_deref(), Some(CAMERA));
    assert!(
        !model.read_with(visual, |m, _| m.workspace_v4.search_open),
        "picking closes the list"
    );
    typed(visual, "@zoom_to");
    let hit = model.read_with(visual, |m, _| m.workspace_v4.search_hits[0].clone());
    assert_eq!(
        (hit.key.path.as_str(), hit.title.as_str()),
        (CAMERA, "zoom_to")
    );
    typed(visual, "#replay cursor");
    assert!(
        model.read_with(visual, |m, _| m.workspace_v4.search_hits.iter().any(
            |hit| hit.line.is_some() && hit.title.to_lowercase().contains("replay cursor")
        ))
    );
    typed(visual, ":20");
    let hit = model.read_with(visual, |m, _| m.workspace_v4.search_hits[0].clone());
    assert_eq!(hit.line, Some(20));
}

/// Tabs open as previews from the tree and stay when pinned (`R46`).
#[gpui::test]
fn a_preview_tab_gives_way_and_a_pinned_one_stays(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    let tabs = |visual: &mut VisualTestContext| {
        model.read_with(visual, |m, _| {
            m.workspace_v4
                .tabs
                .iter()
                .map(|tab| (tab.key.name().to_owned(), tab.preview))
                .collect::<Vec<_>>()
        })
    };
    let before = tabs(visual).len();
    model.update(visual, |m, cx| {
        m.ws_reveal(&FileKey::project("rust-toolchain.toml"), cx);
        cx.notify();
    });
    visual.run_until_parked();
    click(visual, "ws-file:Cargo.toml");
    assert_eq!(tabs(visual).len(), before + 1);
    click(visual, "ws-file:.gitignore");
    let after = tabs(visual);
    assert_eq!(after.len(), before + 1, "the preview gave way: {after:?}");
    assert!(
        after
            .iter()
            .any(|(name, preview)| name == ".gitignore" && *preview)
    );
    model.update(visual, |m, cx| {
        m.ws_pin(&FileKey::project(".gitignore"), cx)
    });
    click(visual, "ws-file:rust-toolchain.toml");
    assert_eq!(tabs(visual).len(), before + 2);
    model.update(visual, |m, cx| {
        m.ws_close_tab(&FileKey::project("rust-toolchain.toml"), cx)
    });
    visual.run_until_parked();
    assert_eq!(tabs(visual).len(), before + 1);
    assert_ne!(
        current(&model, visual).as_deref(),
        Some("rust-toolchain.toml")
    );
}

/// Another branch is read only, marked, and left with one click (`N187`, `R54`).
#[gpui::test]
fn another_branch_is_read_without_leaving_yours(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Branch);
    assert!(there(visual, "ws-notice:branch"));
    assert_eq!(
        model.read_with(visual, |m, _| m.workspace_v4.branch_name()),
        Some("main".into())
    );
    let text = |visual: &mut VisualTestContext| {
        model.read_with(visual, |m, _| {
            m.workspace_v4.doc().unwrap().text.to_string()
        })
    };
    assert!(text(visual).contains("700.0"), "the branch's content");
    click(visual, "ws-edit");
    assert!(model.read_with(visual, |m, _| m.workspace_v4.editing.is_none()));
    click(visual, "ws-diff");
    assert!(there(visual, "ws-diff-view"));
    click(visual, "ws-leave-branch");
    assert!(model.read_with(visual, |m, _| m.workspace_v4.view_branch.is_none()));
    assert!(text(visual).contains("900.0"), "back to yours");
}

/// A file an agent holds opens read only, its lines arrive, and scrolling stops the follow
/// (`N51`, `R47`).
#[gpui::test]
fn a_held_file_is_read_only_and_follows_until_you_scroll(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Live);
    assert!(there(visual, "ws-notice:held"));
    assert!(model.read_with(visual, |m, _| m.workspace_v4.follow));
    click(visual, "ws-edit");
    assert!(model.read_with(visual, |m, _| m.workspace_v4.editing.is_none()));
    let lines = |visual: &mut VisualTestContext| {
        model.read_with(visual, |m, _| m.workspace_v4.doc().unwrap().line_count())
    };
    let before = lines(visual);
    model.update(visual, |m, cx| m.ws_tick(cx));
    visual.run_until_parked();
    assert!(lines(visual) > before, "a line arrived");
    assert!(model.read_with(visual, |m, _| {
        m.workspace_v4
            .arrived
            .as_ref()
            .is_some_and(|arrived| arrived.key.path == LANES && !arrived.lines.is_empty())
    }));
    let code = visual.debug_bounds("ws-source").unwrap();
    visual.simulate_event(ScrollWheelEvent {
        position: code.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(80.0))),
        ..Default::default()
    });
    visual.run_until_parked();
    assert!(!model.read_with(visual, |m, _| m.workspace_v4.follow));
}

/// A note that breaks the language is not written, and says where (`R50`, `ADR-013`).
#[gpui::test]
fn a_note_in_another_language_is_refused(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Refused);
    visual.run_until_parked();
    assert!(there(visual, "ws-problems"));
    assert!(
        model.read_with(visual, |m, _| m.workspace_v4.editing.is_some()),
        "still editing"
    );
    let problems = model.read_with(visual, |m, _| {
        m.workspace_v4.editing.as_ref().unwrap().problems.clone()
    });
    assert!(
        problems.iter().any(|problem| problem.line.is_some()),
        "{problems:?}"
    );
    click(visual, "ws-discard");
    assert!(model.read_with(visual, |m, _| m.workspace_v4.editing.is_none()));
}

/// Text typed while an agent took the file is kept and joined later (`R49`).
#[gpui::test]
fn a_draft_is_kept_and_joined_with_the_new_version(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    open_path(&model, visual, "docs/canvas-guide.md");
    click(visual, "ws-edit");
    let editor = model.read_with(visual, |m, _| {
        m.workspace_v4.editing.as_ref().unwrap().editor.clone()
    });
    let mine = editor
        .read_with(visual, |editor, _| editor.buffer.text().to_string())
        .replace("# The canvas guide", "# The canvas guide, mine");
    editor.update(visual, |editor, cx| editor.reset_plain_text(mine, cx));
    model.update_in(visual, |m, window, cx| m.ws_keep_draft(window, cx));
    visual.run_until_parked();
    // The new version adds a line at the end.
    model.update(visual, |m, cx| {
        let key = FileKey::project("docs/canvas-guide.md");
        let doc = m.workspace_v4.docs.get(&key).unwrap();
        let next = format!("{}\nThe agent's line.\n", doc.text.trim_end());
        let file = ikore_core::workspace_reading::ProjectFile {
            size: next.len() as u64,
            modified_ms: 0,
            revision: "agent".into(),
            bytes: next.into_bytes(),
        };
        let doc = crate::workspace_v4::files::read(key, file);
        m.ws_take(doc, cx);
    });
    visual.run_until_parked();
    click(visual, "ws-edit");
    let joined = model.read_with(visual, |m, cx| {
        m.workspace_v4
            .editing
            .as_ref()
            .unwrap()
            .editor
            .read(cx)
            .buffer
            .text()
            .to_string()
    });
    assert!(joined.contains("# The canvas guide, mine"), "{joined}");
    assert!(joined.contains("The agent's line."), "{joined}");
    assert!(model.read_with(visual, |m, _| m.workspace_v4.drafts.is_empty()));
}

/// The panel says who wrote the file, its commits and the Stars, and a commit opens its diff.
#[gpui::test]
fn the_panel_tells_the_file(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Code);
    assert_eq!(current(&model, visual).as_deref(), Some(CAMERA));
    click(visual, "ws-panel:agents");
    assert_eq!(
        model.read_with(visual, |m, _| m.workspace_v4.panel_tab),
        PanelTab::Agents
    );
    click(visual, "ws-panel:structure");
    assert!(there(visual, "ws-outline:zoom_to"));
    click(visual, "ws-panel:history");
    assert!(there(visual, "ws-commit:c4d8e01"));
    click(visual, "ws-commit:c4d8e01");
    assert!(there(visual, "ws-diff-view"));
    click(visual, "ws-close-diff");
    assert!(there(visual, "ws-source"));
}

/// What changed without a commit reads as one view, binaries only named (`R55`).
#[gpui::test]
fn the_changes_read_together(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    // The group is under the others in the box: close those first.
    model.update(visual, |m, cx| {
        for group in [Group::Now, Group::MostUsed, Group::ByAgent] {
            m.ws_toggle_group(group, cx);
        }
    });
    visual.run_until_parked();
    click(visual, "ws-view-together");
    assert_eq!(current(&model, visual).as_deref(), Some("@changes"));
    assert!(there(visual, format!("ws-diff-head:{LANES}")));
}

/// Links of a page and of a Star's Coordinate lead there, and back returns (`5.3`).
#[gpui::test]
fn links_and_coordinates_lead_and_back_returns(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Note);
    click(visual, "ws-coordinate:star_01JE0QR8F1J4N7Q0T3X6A9D2G5:0");
    assert_eq!(current(&model, visual).as_deref(), Some(CAMERA));
    assert!(model.read_with(visual, |m, _| {
        m.workspace_v4
            .target
            .as_ref()
            .is_some_and(|target| target.line > 30)
    }));
    click(visual, "ws-back");
    assert_eq!(current(&model, visual).as_deref(), Some(ZOOM_NOTE));
}

/// A project that cannot be listed says why and offers to try again.
#[gpui::test]
fn a_project_that_cannot_be_read_says_so(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Error);
    assert!(there(visual, "ws-unread"));
    assert!(there(visual, "ws-retry"));
    assert!(model.read_with(visual, |m, _| m.workspace_v4.error.is_some()));
}

/// A file that appears above the rows in sight does not move them (`steady.rs`).
#[gpui::test]
fn a_new_file_above_leaves_the_tree_where_it_is(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Many);
    let handle = model.read_with(visual, |m, _| {
        m.workspace_v4.tree_scroll.0.borrow().base_handle.clone()
    });
    model.update(visual, |_, cx| {
        handle.set_offset(gpui::point(gpui::px(0.0), gpui::px(-10.0 * ROW_HEIGHT)));
        cx.notify();
    });
    visual.run_until_parked();
    let top = model.read_with(visual, |m, _| m.workspace_v4.rows[10].clone());
    model.update(visual, |m, cx| {
        let mut entries = (*m.workspace_v4.listing.entries).clone();
        entries.push(ikore_core::workspace_reading::ProjectEntry {
            path: "aaa/new.md".into(),
            folder: false,
            ignored: false,
        });
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        m.workspace_v4.listing.entries = std::sync::Arc::new(entries);
        m.workspace_v4.rows_stale = true;
        m.ws_rows(cx);
        cx.notify();
    });
    let down = -f32::from(handle.offset().y);
    assert_eq!(down, 11.0 * ROW_HEIGHT);
    assert_eq!(
        model.read_with(visual, |m, _| m.workspace_v4.rows[11].clone()),
        top
    );
}

/// While writing, the status line says where the caret is.
#[gpui::test]
fn editing_shows_where_the_caret_is(cx: &mut TestAppContext) {
    let (_, visual) = open(cx, Shot::Demo);
    assert!(!there(visual, "status-ws-caret"));
    click(visual, "ws-edit");
    assert!(there(visual, "status-ws-caret"));
}

fn type_over(model: &Entity<AppModel>, visual: &mut VisualTestContext, text: &str) {
    let text = text.to_owned();
    model.update(visual, |m, cx| {
        let editor = m.workspace_v4.editing.as_ref().unwrap().editor.clone();
        editor.update(cx, |editor, cx| editor.reset_plain_text(text, cx));
    });
}

fn typed_now(model: &Entity<AppModel>, visual: &mut VisualTestContext) -> Option<String> {
    model.read_with(visual, |m, cx| {
        let editing = m.workspace_v4.editing.as_ref()?;
        Some(editing.editor.read(cx).buffer.text().to_string())
    })
}

/// Files that change while another screen is up close neither the tabs nor the editor, and a
/// close of the app with unsaved text is stopped.
#[gpui::test]
fn another_screen_keeps_the_editor_and_the_tabs(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    click(visual, "ws-edit");
    type_over(&model, visual, "typed\n");
    let before = model.read_with(visual, |m, _| m.workspace_v4.tabs.len());
    model.update(visual, |m, cx| {
        m.select_view(AppView::Logs, cx);
        m.ws_changed(cx);
        m.select_view(AppView::Workspace, cx);
    });
    visual.run_until_parked();
    assert_eq!(typed_now(&model, visual).as_deref(), Some("typed\n"));
    assert_eq!(
        model.read_with(visual, |m, _| m.workspace_v4.tabs.len()),
        before
    );
    assert!(!model.update(visual, |m, cx| m.ws_may_close(cx)));
}

/// Looking at another branch keeps what was typed as a draft, which comes back.
#[gpui::test]
fn reading_a_branch_keeps_the_typed_text_as_a_draft(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    click(visual, "ws-edit");
    type_over(&model, visual, "typed\n");
    model.update(visual, |m, cx| {
        m.ws_view_branch(Some("feat/canvas-zoom".into()), cx);
    });
    visual.run_until_parked();
    assert_eq!(typed_now(&model, visual), None);
    model.update(visual, |m, cx| m.ws_view_branch(None, cx));
    visual.run_until_parked();
    click(visual, "ws-edit");
    assert_eq!(typed_now(&model, visual).as_deref(), Some("typed\n"));
}

/// Typing while a save is on its way is not lost with the editor.
#[gpui::test]
fn typing_during_a_save_keeps_the_editor(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    click(visual, "ws-edit");
    type_over(&model, visual, "first\n");
    model.update(visual, |m, cx| {
        m.ws_save(cx);
        let editor = m.workspace_v4.editing.as_ref().unwrap().editor.clone();
        editor.update(cx, |editor, cx| {
            editor.reset_plain_text("first and more\n".into(), cx)
        });
    });
    visual.run_until_parked();
    assert_eq!(
        typed_now(&model, visual).as_deref(),
        Some("first and more\n")
    );
    let original = model.read_with(visual, |m, _| {
        m.workspace_v4.editing.as_ref().map(|e| e.original.clone())
    });
    assert_eq!(original.as_deref(), Some("first\n"));
}

/// Environment values have no diff and no editor here, and text that is not UTF-8 is not
/// saved over.
#[gpui::test]
fn secrets_and_other_encodings_are_left_alone(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Env);
    assert!(!there(visual, "ws-diff"));
    model.update(visual, |m, cx| {
        m.ws_toggle_diff(cx);
        assert!(m.workspace_v4.diff.is_none());
    });
    let why = model.read_with(visual, |m, _| {
        let read = |path: &str, bytes: &[u8]| {
            let doc = crate::workspace_v4::files::read(
                FileKey::project(path),
                ikore_core::workspace_reading::ProjectFile {
                    size: bytes.len() as u64,
                    modified_ms: 0,
                    revision: "r".into(),
                    bytes: bytes.to_vec(),
                },
            );
            crate::workspace_v4::view_bars::edit_block(m, &doc.key, &doc)
        };
        (read(".ENV", b"A=1\n"), read("notes.txt", b"a\xe7\xe3o\n"))
    });
    assert!(why.0.is_some_and(|why| why.contains("Values stay hidden")));
    assert!(why.1.is_some_and(|why| why.contains("UTF-8")));
}

/// `Close all` folds every branch of a data file and `Open all` brings them back.
#[gpui::test]
fn a_data_tree_folds_all_at_once(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Data);
    let closed = |visual: &mut VisualTestContext| {
        model.read_with(visual, |m, _| {
            m.workspace_v4
                .data_closed
                .values()
                .map(std::collections::HashSet::len)
                .sum::<usize>()
        })
    };
    click(visual, "ws-data-close-all");
    assert!(closed(visual) >= 4);
    click(visual, "ws-data-open-all");
    assert_eq!(closed(visual), 0);
}

/// Arriving at a file before the project is listed still takes the tree to it.
#[gpui::test]
fn the_tree_goes_to_a_file_arrived_at(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Many);
    let deep = FileKey::project("bench/frames/part_20/frame_10000.json");
    model.update(visual, |m, cx| {
        // As on a first visit: the files are still being listed.
        m.workspace_v4.listing = Default::default();
        m.workspace_v4.rows = Default::default();
        m.workspace_v4.rows_stale = true;
        m.ws_open(deep.clone(), Default::default(), cx);
        m.ws_list(cx);
    });
    visual.run_until_parked();
    let (row, top) = model.read_with(visual, |m, _| {
        let state = &m.workspace_v4;
        let at = state
            .rows
            .iter()
            .position(|row| row.key() == Some(&deep))
            .expect("the file has a row");
        let top = -f32::from(state.tree_scroll.0.borrow().base_handle.offset().y);
        (at as f32 * ROW_HEIGHT, top)
    });
    assert!(top > 0.0 && row >= top, "row {row}, top {top}");
}

/// A click of the developer's own that reorders `Highlighted` does not drag the box along:
/// the group a branch brings is in sight.
#[gpui::test]
fn reading_a_branch_shows_its_group_in_the_box(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    let row = visual
        .debug_bounds("ws-hl:Now:crates/ikore-ui/src/pulsations/lanes.rs")
        .expect("the row of the writer");
    visual.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
    visual.run_until_parked();
    // As the branch chip does.
    model.update(visual, |m, cx| {
        m.set_inspected_branch(Some("feat/canvas-zoom".into()), cx);
        m.ws_view_branch(Some("feat/canvas-zoom".into()), cx);
    });
    visual.run_until_parked();
    let list = visual.debug_bounds("ws-highlight-scroll").expect("the box");
    let group = visual.debug_bounds("ws-group:Differs").expect("its group");
    assert!(group.top() >= list.top(), "{group:?} above {list:?}");
    // Full, the box scrolls: its rows are not squeezed.
    assert_eq!(f32::from(group.size.height), 22.0);
}

/// While a file is edited, the panel says what is not saved yet.
#[gpui::test]
fn the_panel_shows_what_is_not_saved_yet(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    assert!(visual.debug_bounds("ws-unsaved").is_none());
    model.update_in(visual, |m, window, cx| m.ws_start_edit(window, cx));
    visual.run_until_parked();
    let editor = model.read_with(visual, |m, _| {
        m.workspace_v4
            .editing
            .as_ref()
            .expect("editing")
            .editor
            .clone()
    });
    // Nothing typed yet: no lines to show.
    assert!(visual.debug_bounds("ws-unsaved").is_none());
    editor.update(visual, |editor, cx| editor.insert_text("a new line\n", cx));
    visual.run_until_parked();
    assert!(visual.debug_bounds("ws-unsaved").is_some());
    assert!(visual.debug_bounds("ws-theirs").is_none());
}

/// A save of the demonstration is kept: reading the file again gives it back.
#[gpui::test]
fn what_the_demonstration_saves_is_read_back(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    model.update_in(visual, |m, window, cx| m.ws_start_edit(window, cx));
    visual.run_until_parked();
    let (key, editor) = model.read_with(visual, |m, _| {
        let editing = m.workspace_v4.editing.as_ref().expect("editing");
        (editing.key.clone(), editing.editor.clone())
    });
    editor.update(visual, |editor, cx| editor.insert_text("Kept line\n", cx));
    model.update(visual, |m, cx| m.ws_save(cx));
    visual.run_until_parked();
    // Read again from the backend, as a visit later would.
    model.update(visual, |m, cx| {
        m.workspace_v4.docs.remove(&key);
        m.ws_open(key.clone(), Default::default(), cx);
    });
    visual.run_until_parked();
    model.read_with(visual, |m, _| {
        assert!(m.workspace_v4.editing.is_none());
        let doc = m.workspace_v4.doc().expect("read again");
        assert!(doc.text.starts_with("Kept line\n"), "{}", &doc.text[..40]);
    });
    // Editing what was saved and reading it again is no conflict.
    model.update_in(visual, |m, window, cx| m.ws_start_edit(window, cx));
    model.update(visual, |m, cx| {
        m.workspace_v4.docs.remove(&key);
        m.ws_open(key.clone(), Default::default(), cx);
    });
    visual.run_until_parked();
    model.read_with(visual, |m, _| {
        let editing = m.workspace_v4.editing.as_ref().expect("editing");
        assert_eq!(editing.conflict, None);
    });
}

/// Find goes round the matches, replace takes one and all takes the rest in one undo.
#[gpui::test]
fn words_are_found_and_replaced_in_the_editor(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    model.update_in(visual, |m, window, cx| m.ws_start_edit(window, cx));
    visual.run_until_parked();
    model.update_in(visual, |m, window, cx| m.ws_open_find(false, window, cx));
    visual.run_until_parked();
    assert!(visual.debug_bounds("ws-find-line").is_some());
    let (editor, words, with) = model.read_with(visual, |m, _| {
        let editing = m.workspace_v4.editing.as_ref().expect("editing");
        let find = editing.find.as_ref().expect("find");
        (
            editing.editor.clone(),
            find.words.clone(),
            find.with.clone(),
        )
    });
    words.update(visual, |input, cx| input.set_value("ikore", cx));
    with.update(visual, |input, cx| input.set_value("Hearth", cx));
    visual.run_until_parked();
    let count = |editor: &crate::NativeEditor, word: &str| editor.buffer.find(word).len();
    let (all, first) = editor.read_with(visual, |editor, _| {
        (count(editor, "ikore"), editor.buffer.selected_chars())
    });
    assert!(all > 2);
    assert_eq!(first.len(), 5);
    model.update(visual, |m, cx| m.ws_find_step(true, cx));
    model.update(visual, |m, cx| m.ws_find_step(false, cx));
    assert_eq!(
        editor.read_with(visual, |editor, _| editor.buffer.selected_chars()),
        first
    );
    model.update(visual, |m, cx| m.ws_replace_one(cx));
    editor.read_with(visual, |editor, _| {
        assert_eq!(count(editor, "ikore"), all - 1);
        assert_eq!(count(editor, "Hearth"), 1);
    });
    model.update(visual, |m, cx| m.ws_replace_all(cx));
    editor.read_with(visual, |editor, _| {
        assert_eq!(count(editor, "ikore"), 0);
        assert_eq!(count(editor, "Hearth"), all);
    });
    model.update_in(visual, |m, window, cx| m.ws_close_find(window, cx));
    model.read_with(visual, |m, _| {
        let editing = m.workspace_v4.editing.as_ref().expect("still editing");
        assert!(editing.find.is_none());
    });
}

/// The line between `Highlighted` and the tree stays where it is while the pointer is in the
/// tree, however many frames are drawn; only the developer moves it.
#[gpui::test]
fn the_tree_never_climbs_over_highlighted(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    let height = |visual: &mut VisualTestContext| {
        f32::from(
            visual
                .debug_bounds("ws-highlight-box")
                .expect("the box")
                .size
                .height,
        )
    };
    let before = height(visual);
    let tree = visual.debug_bounds("ws-tree-box").expect("the tree");
    visual.simulate_mouse_move(tree.center(), None, Modifiers::default());
    for _ in 0..40 {
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
        assert_eq!(height(visual), before);
    }
    // An agent takes one more file: the box scrolls inside and the tree stays.
    visual.simulate_mouse_move(point(px(900.0), px(400.0)), None, Modifiers::default());
    model.update(visual, |m, cx| {
        m.workspace_v4
            .reading
            .push(("Cargo.toml".into(), "Lince".into(), "Run #9".into()));
        cx.notify();
    });
    visual.run_until_parked();
    assert_eq!(height(visual), before);
    // Neither do the first changes of a project, nor the first files opened in it.
    model.update(visual, |m, cx| {
        m.workspace_v4.visits.clear();
        m.workspace_v4.listing.git.changes.clear();
        m.workspace_v4.highlight_fit = Default::default();
        cx.notify();
    });
    visual.run_until_parked();
    let few = height(visual);
    let changes = [(
        "a.md".to_owned(),
        ikore_core::workspace_reading::Change::Modified,
    )];
    model.update(visual, |m, cx| {
        m.workspace_v4.listing.git.changes = changes.into_iter().collect();
        m.ws_visit(&FileKey::project("README.md"));
        m.ws_visit(&FileKey::project("Cargo.toml"));
        cx.notify();
    });
    visual.run_until_parked();
    assert_eq!(height(visual), few);
    model.update(visual, |m, cx| {
        m.workspace_v4.highlight_fit = Default::default();
        cx.notify();
    });
    visual.run_until_parked();
    let before = height(visual);
    // Dragged, it is where it was left; a double click fits it again.
    let line = visual.debug_bounds("ws-split").expect("the line").center();
    let to = point(line.x, line.y - px(140.0));
    visual.simulate_mouse_down(line, gpui::MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(
        point(line.x, line.y - px(20.0)),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    visual.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
    assert!(
        (height(visual) - (before - 140.0)).abs() < 8.0,
        "{}",
        height(visual)
    );
}

/// The name of the agent rests on the line it wrote: it does not come down again when the line
/// stops entering, or when the glow ends.
#[gpui::test]
fn the_name_of_the_writer_comes_down_once(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Live);
    for passed in [360, 460, 1_700, 9_000] {
        model.update(visual, |m, cx| {
            let last = m.workspace_v4.doc().expect("lanes").line_count() - 1;
            m.workspace_v4.arrived = Some(crate::workspace_v4::Arrived {
                key: FileKey::project(LANES),
                lines: [last].into_iter().collect(),
                at: std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_millis(passed))
                    .expect("the clock"),
            });
            m.workspace_v4
                .line_scroll
                .scroll_to_item(last, gpui::ScrollStrategy::Center);
            cx.notify();
        });
        visual.run_until_parked();
        let caret = visual.debug_bounds("ws-writer-caret").expect("the caret");
        let row = visual.debug_bounds("ws-writer-row").expect("its line");
        assert_eq!(caret.top(), row.top(), "after {passed} ms");
    }
}

/// Every tab is as wide as the others, shows its type and its close button, and closing one
/// brings the next close button to the same place.
#[gpui::test]
fn tabs_are_alike_and_close_under_a_still_pointer(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    for path in [
        "docs/canvas-guide.md",
        "docs/api/github-checks.yaml",
        "docs/schemas/test-plan.schema.json",
        "bench/frame-times.csv",
        "Cargo.toml",
        "rust-toolchain.toml",
        "notebooks/frame-budget.ipynb",
    ] {
        open_path(&model, visual, path);
    }
    let tabs = model.read_with(visual, |m, _| {
        m.workspace_v4
            .tabs
            .iter()
            .map(|tab| tab.key.id())
            .collect::<Vec<_>>()
    });
    for id in &tabs {
        let tab = visual
            .debug_bounds(leak(format!("ws-tab:{id}")))
            .expect("a tab");
        assert_eq!(f32::from(tab.size.width), crate::workspace_v4::TAB_WIDTH);
    }
    // From the first tab, the pointer never moves and every tab closes.
    model.update(visual, |m, cx| {
        let first = m.workspace_v4.tabs[0].key.clone();
        m.ws_select_tab(first, cx);
    });
    visual.run_until_parked();
    let place = visual
        .debug_bounds("ws-tab-close:0")
        .expect("a close button")
        .center();
    visual.simulate_mouse_move(place, None, Modifiers::default());
    for left in (0..tabs.len()).rev() {
        visual.simulate_click(place, Modifiers::default());
        visual.run_until_parked();
        assert_eq!(
            model.read_with(visual, |m, _| m.workspace_v4.tabs.len()),
            left
        );
    }
    use crate::workspace_v4::view::tab_name;
    assert_eq!(tab_name("canvas-zoom.md"), ("canvas-zoom", ".md"));
    assert_eq!(tab_name(".env"), (".env", ""));
    assert_eq!(tab_name("LICENSE"), ("LICENSE", ""));
    let cut = |name: &str| crate::workspace_v4::view::cut_name(name, 100.0, |_| 10.0);
    assert_eq!(cut("lanes.rs"), "lanes.rs");
    assert_eq!(cut("presentation-v4.pptx"), "pre…\u{200a}.pptx");
}

/// The tasks of the read me, by where each `[ ]` is, and whether it is done.
fn tasks_of(model: &Entity<AppModel>, visual: &mut VisualTestContext) -> Vec<(usize, bool)> {
    use ikore_editor::rich::Block;
    model.read_with(visual, |m, _| {
        let doc = m.workspace_v4.doc().expect("a page");
        doc.blocks
            .iter()
            .filter_map(|block| match block {
                Block::List { items, .. } => Some(items),
                _ => None,
            })
            .flatten()
            .filter_map(|item| Some((item.at, item.task?)))
            .collect()
    })
}

/// A task is ticked where it is read: the page shows it at once, keeps its place, and the file
/// is saved behind it, however fast the ticks come.
#[gpui::test]
fn a_task_is_ticked_in_the_reading(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    let before = tasks_of(&model, visual);
    assert_eq!(
        before.iter().map(|task| task.1).collect::<Vec<_>>(),
        [true, true, false]
    );
    // Down to the tasks, at the end of the page.
    model.update(visual, |m, cx| {
        let (_, items, list) = m.workspace_v4.page_list.as_ref().expect("the page");
        list.scroll_to(gpui::ListOffset {
            item_ix: items - 1,
            offset_in_item: px(0.0),
        });
        cx.notify();
    });
    visual.run_until_parked();
    let place = |visual: &mut VisualTestContext| {
        visual
            .debug_bounds(leak(format!("ws-task:{}", before[2].0)))
            .expect("the last task")
    };
    let at = place(visual);
    click(visual, format!("ws-task:{}", before[2].0));
    assert_eq!(place(visual), at, "the page moved");
    assert!(tasks_of(&model, visual)[2].1);
    // Two more before the first of them is saved.
    model.update(visual, |m, cx| {
        let key = FileKey::project("README.md");
        m.ws_tick_task(&key, before[0].0, cx);
        m.ws_tick_task(&key, before[1].0, cx);
    });
    visual.run_until_parked();
    // Read from the backend again, it is what was ticked.
    model.update(visual, |m, cx| {
        assert!(m.workspace_v4.ticking.is_empty());
        let key = FileKey::project("README.md");
        m.workspace_v4.docs.remove(&key);
        m.ws_open(key, Default::default(), cx);
    });
    visual.run_until_parked();
    assert_eq!(
        tasks_of(&model, visual)
            .iter()
            .map(|task| task.1)
            .collect::<Vec<_>>(),
        [false, false, true]
    );
}

/// A file an agent holds is not ticked, and says why.
#[gpui::test]
fn a_task_of_a_held_file_is_left_alone(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    let before = tasks_of(&model, visual);
    model.update(visual, |m, cx| {
        let mut holder = m.workspace_v4.agents.holders[0].clone();
        holder.path = "README.md".into();
        m.workspace_v4.agents.holders.push(holder);
        m.ws_tick_task(&FileKey::project("README.md"), before[0].0, cx);
    });
    visual.run_until_parked();
    assert_eq!(tasks_of(&model, visual), before);
}

/// A diagram zooms where it is with `Ctrl` and the wheel, which alone scrolls the page; opened
/// large, the wheel zooms, a drag moves it and `Esc` goes back.
#[gpui::test]
fn a_diagram_is_looked_at_closely(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    model.update(visual, |m, cx| {
        let doc = m.workspace_v4.doc().cloned().expect("the page");
        let at = doc
            .blocks
            .iter()
            .position(|block| matches!(block, ikore_editor::rich::Block::Diagram { .. }))
            .expect("a diagram");
        let (_, _, list) = m.workspace_v4.page_list.as_ref().expect("the page");
        list.scroll_to(gpui::ListOffset {
            item_ix: at,
            offset_in_item: px(0.0),
        });
        cx.notify();
    });
    visual.run_until_parked();
    let line = model.read_with(visual, |m, _| {
        *m.workspace_v4
            .doc()
            .expect("the page")
            .diagrams
            .keys()
            .next()
            .expect("a diagram")
    });
    let inline = format!("ws-diagram-lens:project:README.md:{line}");
    let scale = |visual: &mut VisualTestContext, id: &str| {
        let id = gpui::SharedString::from(id.to_owned());
        model.read_with(visual, |m, _| {
            m.workspace_v4
                .lenses
                .get(&id)
                .and_then(|lens| lens.at)
                .map(|at| at.0)
        })
    };
    let id = model.read_with(visual, |m, _| {
        m.workspace_v4
            .lenses
            .keys()
            .find(|id| id.starts_with("ws-diagram-lens:"))
            .map(ToString::to_string)
            .unwrap_or(inline)
    });
    let place = visual
        .debug_bounds(leak(id.clone()))
        .expect("the diagram")
        .center();
    let wheel = |visual: &mut VisualTestContext, y: f32, control: bool| {
        visual.simulate_event(ScrollWheelEvent {
            position: place,
            delta: ScrollDelta::Pixels(point(px(0.0), px(y))),
            modifiers: Modifiers {
                control,
                ..Default::default()
            },
            ..Default::default()
        });
        visual.run_until_parked();
    };
    visual.simulate_mouse_move(place, None, Modifiers::default());
    wheel(visual, 120.0, true);
    assert!(scale(visual, &id).is_some_and(|scale| scale > 1.0));
    let kept = scale(visual, &id);
    wheel(visual, -30.0, false);
    assert_eq!(
        scale(visual, &id),
        kept,
        "the page scrolls, the diagram stays"
    );
    // The bar that comes with the pointer stays under it and answers: larger, then large.
    let press = |visual: &mut VisualTestContext, name: &str| {
        let button = visual
            .debug_bounds(leak(format!("{name}:{id}")))
            .expect("a button")
            .center();
        // From outside, as a hand comes: the bar shows because of where it is.
        visual.simulate_mouse_move(point(px(2.0), px(2.0)), None, Modifiers::default());
        visual.run_until_parked();
        for _ in 0..3 {
            visual.simulate_mouse_move(button, None, Modifiers::default());
            visual.update(|window, _| window.refresh());
            visual.run_until_parked();
        }
        visual.simulate_click(button, Modifiers::default());
        visual.run_until_parked();
    };
    press(visual, "ws-zoom-in");
    assert!(scale(visual, &id) > kept, "the button zooms");
    press(visual, "ws-enlarge");
    assert!(there(visual, "ws-stage"));
    assert_eq!(
        model.read_with(visual, |m, _| m.workspace_v4.stage.clone()),
        Some(crate::workspace_v4::lens::Stage::Diagram(
            FileKey::project("README.md"),
            line
        ))
    );
    let large = model.read_with(visual, |m, _| {
        m.workspace_v4
            .lenses
            .keys()
            .find(|id| id.starts_with("ws-stage:"))
            .map(ToString::to_string)
            .expect("the large one")
    });
    wheel(visual, 240.0, false);
    let zoomed = scale(visual, &large).expect("zoomed");
    assert!(zoomed > 1.5, "{zoomed}");
    let at = |visual: &mut VisualTestContext| {
        let id = gpui::SharedString::from(large.clone());
        model.read_with(visual, |m, _| m.workspace_v4.lenses[&id].at.expect("moved"))
    };
    let from = at(visual);
    visual.simulate_mouse_down(place, gpui::MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
    let to = point(place.x + px(40.0), place.y + px(25.0));
    visual.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
    let now = at(visual);
    assert!((now.1 - from.1 - 40.0).abs() < 1.0 && (now.2 - from.2 - 25.0).abs() < 1.0);
    model.update_in(visual, |m, window, cx| assert!(m.ws_escape(window, cx)));
    model.read_with(visual, |m, _| assert_eq!(m.workspace_v4.stage, None));
}

/// Words are picked with the pointer in code and in a page, found with `Ctrl+F`, and copied.
#[gpui::test]
fn words_are_picked_found_and_copied(cx: &mut TestAppContext) {
    use crate::workspace_v4::pick::{Picked, Spot};
    let (model, visual) = open(cx, Shot::Code);
    let key = FileKey::project(CAMERA);
    let spot = |row, piece, at| Spot { row, piece, at };
    model.update(visual, |m, _| {
        m.workspace_v4.picked = Some(Picked {
            key: key.clone(),
            from: spot(5, 0, 4),
            to: spot(3, 0, 4),
            dragging: false,
        });
    });
    assert_eq!(
        model
            .read_with(visual, |m, _| m.ws_picked_text())
            .as_deref(),
        Some("gpui::{point, Pixels, Point};\n\nuse ")
    );
    // By hand: a double click takes the word, and `Ctrl+C` copies it.
    let row = visual.debug_bounds("ws-source").expect("the code");
    let place = point(row.left() + px(90.0), row.top() + px(6.0 + 20.0 * 3.5));
    for count in 1..=2 {
        visual.simulate_event(gpui::MouseDownEvent {
            position: place,
            button: gpui::MouseButton::Left,
            click_count: count,
            modifiers: Modifiers::default(),
            first_mouse: false,
        });
        visual.simulate_event(gpui::MouseUpEvent {
            position: place,
            button: gpui::MouseButton::Left,
            click_count: count,
            modifiers: Modifiers::default(),
        });
    }
    visual.run_until_parked();
    let word = model
        .read_with(visual, |m, _| m.ws_picked_text())
        .expect("a word");
    assert!(["use", "gpui"].contains(&word.as_str()), "{word}");
    model.update_in(visual, |m, _, cx| assert!(m.ws_copy_picked(cx)));
    assert_eq!(
        visual.read_from_clipboard().and_then(|item| item.text()),
        Some(word)
    );
    // Find, in the code and then in a page.
    model.update_in(visual, |m, window, cx| {
        m.workspace_v4.picked = None;
        assert!(m.ws_seek_open(window, cx));
    });
    visual.run_until_parked();
    assert!(there(visual, "ws-seek-line"));
    let seek = |visual: &mut VisualTestContext, words: &str| {
        let input = model.read_with(visual, |m, _| {
            m.workspace_v4.seek.as_ref().expect("open").input.clone()
        });
        input.update(visual, |input, cx| input.set_value(words, cx));
        visual.run_until_parked();
        model.read_with(visual, |m, _| {
            let seek = m.workspace_v4.seek.as_ref().expect("open");
            (seek.found.len(), seek.at)
        })
    };
    let (many, _) = seek(visual, "ZOOM");
    assert!(many > 5, "{many}");
    model.update(visual, |m, cx| {
        let before = m.workspace_v4.seek.as_ref().expect("open").at;
        m.ws_seek_step(false, cx);
        m.ws_seek_step(true, cx);
        assert_eq!(m.workspace_v4.seek.as_ref().expect("open").at, before);
    });
    open_path(&model, visual, "README.md");
    assert!(seek(visual, "canvas").0 >= 3, "the words of the page");
    // All of the page, as it was written: cells by tabs, blocks apart.
    let all = model.update(visual, |m, cx| {
        assert!(m.ws_pick_all(cx));
        m.ws_picked_text().expect("the page")
    });
    assert!(all.starts_with("Ikore\n\nIkore is a native"), "{all}");
    assert!(all.contains("Canvas\tthe canvas guide\n"), "{all}");
    model.update_in(visual, |m, window, cx| {
        assert!(m.ws_escape(window, cx));
        assert!(m.workspace_v4.seek.is_none());
    });
    // A table has a filter of its own.
    open_path(&model, visual, "bench/frame-times.csv");
    model.update_in(visual, |m, window, cx| {
        assert!(m.ws_seek_open(window, cx));
        assert!(m.workspace_v4.seek.is_none());
    });
}

/// A log reads in columns, and what is picked over them is still the line as it is written.
#[gpui::test]
fn a_log_in_columns_is_picked_as_it_is_written(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Log);
    let line = model.read_with(visual, |m, _| {
        let doc = m
            .workspace_v4
            .docs
            .values()
            .find(|doc| doc.key.path.ends_with(".log"))
            .cloned()
            .expect("the log");
        doc.line(0).to_owned()
    });
    assert!(line.contains(" INFO ikore::app "), "{line}");
    let log = visual.debug_bounds("ws-log").expect("the log");
    let y = log.top() + px(38.0 + 4.0 + 10.0);
    let (from, to) = (
        point(log.left() + px(49.0), y),
        point(log.left() + px(560.0), y),
    );
    visual.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
    let picked = model
        .read_with(visual, |m, _| m.ws_picked_text())
        .expect("a stretch of the line");
    assert!(line.starts_with(&picked), "{picked}");
    assert!(picked.contains("INFO ikore::app started"), "{picked}");
    // Only one level, then all of them again.
    let lines = |visual: &mut VisualTestContext| {
        model.read_with(visual, |m, _| m.workspace_v4.log_only.is_some())
    };
    click(visual, "ws-log:error");
    assert!(lines(visual));
    click(visual, "ws-log:error");
    assert!(!lines(visual));
}

/// The first operation of an API is open and the others are one line, each file on its own.
#[gpui::test]
fn the_operations_of_an_api_fold_by_file(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Api);
    let height = |visual: &mut VisualTestContext, at: usize| {
        let first = visual
            .debug_bounds(leak(format!("ws-endpoint:{at}")))
            .expect("the operation");
        let next = visual
            .debug_bounds(leak(format!("ws-endpoint:{}", at + 1)))
            .expect("the one after it");
        f32::from(next.top() - first.top())
    };
    let open_first = height(visual, 0);
    assert!(
        open_first > 90.0,
        "the first shows what it holds: {open_first}"
    );
    click(visual, "ws-endpoint:0");
    let folded = height(visual, 0);
    assert!(folded < open_first, "{folded}");
    let key = model
        .read_with(visual, |m, _| m.workspace_v4.current.clone())
        .expect("a file");
    model.read_with(visual, |m, _| {
        assert_eq!(m.workspace_v4.open_cells.len(), 1);
        assert!(m.workspace_v4.open_cells.contains(&(key.clone(), 0)));
        assert!(
            !m.workspace_v4
                .open_cells
                .contains(&(FileKey::project("other.yaml"), 0))
        );
    });
}

/// An agent has the colour of its role here too: the one Logs and Pipelines give it.
#[gpui::test]
fn an_agent_has_the_colour_of_its_role(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Live);
    model.read_with(visual, |m, _| {
        let touch = m
            .workspace_v4
            .agents
            .touches
            .iter()
            .find(|touch| touch.agent == "Ferro")
            .expect("Ferro wrote something");
        let role = touch.agent_id.replace("_agent", "");
        assert!(!role.is_empty());
        assert_eq!(
            m.workspace_v4.agent_ink("Ferro"),
            crate::pipelines_v4::blocks::role_color(&role)
        );
    });
}

/// The place in a page is told by its title, as the place in code is told by its symbol.
#[gpui::test]
fn the_top_line_follows_the_titles_of_a_page(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Nebula);
    // Low enough for the page to scroll.
    visual.simulate_resize(size(px(1440.0), px(480.0)));
    visual.run_until_parked();
    let place = |visual: &mut VisualTestContext| {
        model.read_with(visual, |m, _| m.ws_symbol().map(|symbol| symbol.label()))
    };
    let first = place(visual);
    model.update(visual, |m, cx| {
        let (_, _, list) = m.workspace_v4.page_list.as_ref().expect("a page");
        list.scroll_to(gpui::ListOffset {
            item_ix: list.item_count() - 1,
            offset_in_item: px(0.0),
        });
        cx.notify();
    });
    visual.run_until_parked();
    let last = place(visual);
    assert!(last.is_some(), "a title is over the end of the page");
    assert_ne!(first, last);
}

/// A file in a folder Git ignores is lit in the tree, and reading it does not fold its folder.
#[gpui::test]
fn a_file_of_an_ignored_folder_is_lit_in_the_tree(cx: &mut TestAppContext) {
    use crate::workspace_v4::{Root, tree::Row};
    let (model, visual) = open(cx, Shot::Log);
    let place = |visual: &mut VisualTestContext| {
        model.update(visual, |m, cx| {
            m.ws_rows(cx);
            let state = &m.workspace_v4;
            let open = state
                .rows
                .iter()
                .any(|row| matches!(row, Row::Folder { path, open: true, .. } if path == "logs"));
            let lit = state
                .rows
                .iter()
                .any(|row| row.key().is_some() && row.key() == state.current.as_ref());
            (open, lit)
        })
    };
    assert_eq!(place(visual), (true, true), "opened by its name");
    let log = model
        .read_with(visual, |m, _| m.workspace_v4.current.clone())
        .expect("the log");
    // From the tree: its folder is folded, unfolded, and the file is opened again.
    open_path(&model, visual, "README.md");
    for open in [false, true] {
        model.update(visual, |m, cx| {
            m.ws_toggle_folder(Root::Project, "logs".into(), cx);
        });
        visual.run_until_parked();
        assert_eq!(place(visual).0, open);
    }
    click(visual, format!("ws-file:{}", log.id()));
    assert_eq!(place(visual), (true, true), "opened from the tree");
}

/// The same in code: the symbol over the first lines in sight, by its line, since names repeat.
#[gpui::test]
fn the_top_line_follows_the_symbols_of_the_code(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Structure);
    visual.simulate_resize(size(px(1440.0), px(480.0)));
    visual.run_until_parked();
    let place = |visual: &mut VisualTestContext| {
        model.read_with(visual, |m, _| m.ws_symbol().map(|symbol| symbol.line))
    };
    let first = place(visual);
    model.update(visual, |m, cx| {
        let scroll = m.workspace_v4.line_scroll.0.borrow().base_handle.clone();
        scroll.set_offset(point(px(0.0), px(-28.0 * crate::workspace_v4::CODE_LINE)));
        cx.notify();
    });
    visual.run_until_parked();
    let last = place(visual).expect("a function is over the lines in sight");
    assert!(last > 20, "{last}");
    assert_ne!(first, Some(last));
}

/// What was picked in a page that is written again does not cut a letter of the new text.
#[gpui::test]
fn a_page_written_again_keeps_the_pick_inside_its_letters(cx: &mut TestAppContext) {
    use crate::workspace_v4::pick::{Picked, Spot};
    let (model, visual) = open(cx, Shot::Demo);
    let key = FileKey::project("README.md");
    model.update(visual, |m, cx| {
        let file = ikore_core::workspace_reading::ProjectFile {
            size: 0,
            modified_ms: 0,
            revision: "again".into(),
            bytes: "\u{e1}\u{e9}\u{ed}\u{f3}\n".as_bytes().to_vec(),
        };
        let doc = crate::workspace_v4::files::read(key.clone(), file);
        m.workspace_v4
            .docs
            .insert(key.clone(), std::sync::Arc::new(doc));
        let spot = |at| Spot {
            row: 0,
            piece: 0,
            at,
        };
        m.workspace_v4.picked = Some(Picked {
            key: key.clone(),
            from: spot(1),
            to: spot(5),
            dragging: false,
        });
        cx.notify();
    });
    visual.run_until_parked();
    assert_eq!(
        model
            .read_with(visual, |m, _| m.ws_picked_text())
            .as_deref(),
        Some("\u{e1}\u{e9}")
    );
}

/// The list of changes tells how much each file changed, and a title of a note can be edited
/// where it is read.
#[gpui::test]
fn the_changes_are_counted_and_the_titles_have_a_pencil(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Changes);
    model.read_with(visual, |m, _| {
        let counts = &m.workspace_v4.change_counts;
        let (added, _) = counts.get(LANES).expect("the lanes changed");
        assert!(*added > 0);
    });
    open_path(&model, visual, ZOOM_NOTE);
    let title = model.read_with(visual, |m, _| {
        let doc = m.workspace_v4.doc().expect("the note");
        doc.blocks
            .iter()
            .position(|block| matches!(block, ikore_editor::rich::Block::Heading { level: 2, .. }))
            .expect("a part")
    });
    assert!(there(visual, format!("ws-block:{title}")));
}

/// The editor opens where it was being read.
#[gpui::test]
fn editing_begins_where_it_was_read(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    let line = model.update_in(visual, |m, window, cx| {
        let doc = m.workspace_v4.doc().cloned().expect("the page");
        let line = doc.blocks[doc.blocks.len() - 1].line() - 1;
        m.ws_edit_at(line, window, cx);
        line
    });
    visual.run_until_parked();
    let caret = model.read_with(visual, |m, cx| {
        let editing = m.workspace_v4.editing.as_ref().expect("editing");
        editing.editor.read(cx).buffer.selection().head
    });
    assert_eq!((caret.line, caret.column), (line, 0));
}

/// A table is sorted by the column that is clicked: up, down, and as it was written.
#[gpui::test]
fn a_table_is_sorted_by_its_columns(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Sheets);
    let sort = |visual: &mut VisualTestContext| {
        click(visual, "ws-column:2");
        model.read_with(visual, |m, _| m.workspace_v4.table_sort)
    };
    assert_eq!(sort(visual), Some((2, false)));
    assert_eq!(sort(visual), Some((2, true)));
    assert_eq!(sort(visual), None);
    click(visual, "ws-sheet:1");
    assert_eq!(model.read_with(visual, |m, _| m.workspace_v4.sheet), 1);
}

/// The keys of the reading are not taken from a field that has the keyboard, and the pencil of a
/// block opens the editor on its line.
#[gpui::test]
fn the_keys_and_the_pencil_answer_where_they_should(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    model.update_in(visual, |m, window, _| m.shell_focus.focus(window));
    visual.run_until_parked();
    let tabs =
        |visual: &mut VisualTestContext| model.read_with(visual, |m, _| m.workspace_v4.tabs.len());
    let before = tabs(visual);
    visual.simulate_keystrokes("ctrl-tab");
    assert_ne!(current(&model, visual).as_deref(), Some("README.md"));
    visual.simulate_keystrokes("ctrl-shift-tab");
    assert_eq!(current(&model, visual).as_deref(), Some("README.md"));
    // The field of something else, as a terminal or a chat would have.
    for key in ["w", "a", "c", "f"] {
        let taken = model.update_in(visual, |m, window, cx| {
            let other = cx.focus_handle();
            other.focus(window);
            let event = gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse(&format!("ctrl-{key}")).expect("a key"),
                is_held: false,
            };
            m.ws_ctrl_key(&event, window, cx)
        });
        assert!(!taken, "ctrl-{key} was taken");
    }
    assert_eq!(tabs(visual), before);
    model.update_in(visual, |m, window, _| m.shell_focus.focus(window));
    visual.simulate_keystrokes("ctrl-f");
    visual.run_until_parked();
    assert!(there(visual, "ws-seek-line"));
    model.update_in(visual, |m, window, cx| m.ws_seek_close(window, cx));
    visual.run_until_parked();
    // The pencil stays as the pointer comes to it from the block.
    let block = visual.debug_bounds("ws-block:2").expect("a paragraph");
    visual.simulate_mouse_move(block.center(), None, Modifiers::default());
    visual.run_until_parked();
    let pencil = visual
        .debug_bounds("ws-edit-here:2")
        .expect("a pencil")
        .center();
    for x in [60.0, 20.0, 0.0] {
        let to = point(pencil.x + px(x), pencil.y);
        visual.simulate_mouse_move(to, None, Modifiers::default());
        visual.run_until_parked();
    }
    visual.simulate_click(pencil, Modifiers::default());
    visual.run_until_parked();
    let line = model.read_with(visual, |m, cx| {
        let editing = m.workspace_v4.editing.as_ref().expect("editing");
        editing.editor.read(cx).buffer.selection().head.line
    });
    assert_eq!(line, 5, "the paragraph under the note");
    visual.simulate_keystrokes("ctrl-w");
    assert_eq!(tabs(visual), before - 1, "the tab of what is open closes");
}

/// The question about the Sky of a project does not take the room of what is read.
#[gpui::test]
fn the_question_about_the_sky_is_one_line_over_a_file(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Demo);
    assert!(!there(visual, "ws-mapping-line"));
    model.update(visual, |m, cx| {
        m.workspace.update(cx, |workspace, _| {
            workspace.brownfield.state = crate::workspace::BrownfieldOnboardingState::Pending;
        });
        cx.notify();
    });
    visual.run_until_parked();
    let line = visual.debug_bounds("ws-mapping-line").expect("one line");
    assert!(line.size.height <= px(33.0));
    assert!(!there(visual, "onboarding:workspace:whole"));
    let choose = visual.debug_bounds("ws-mapping-choose").expect("a choice");
    visual.simulate_click(choose.center(), Modifiers::default());
    visual.run_until_parked();
    assert!(there(visual, "onboarding:workspace:whole"));
}

/// The check a PNG has at the end of each of its parts.
fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

/// Files of other programs are read as they are: a sheet parted by `;`, text of an old program
/// or of PowerShell, and a page with the mark of its encoding, whose tasks are where they are.
#[test]
fn files_of_other_programs_are_read_as_they_are() {
    use crate::workspace_v4::files::{Kind, read};
    let read = |path: &str, bytes: &[u8]| {
        read(
            FileKey::project(path),
            ikore_core::workspace_reading::ProjectFile {
                size: bytes.len() as u64,
                modified_ms: 0,
                revision: "r".into(),
                bytes: bytes.to_vec(),
            },
        )
    };
    let sheet = read("a.csv", b"nome;pre\xe7o\r\nP\xe3o;R$ 1.234,50\r\n");
    let table = sheet.table.expect("a table");
    assert_eq!(table.head, ["nome", "pre\u{e7}o"]);
    assert_eq!(table.rows[0], ["P\u{e3}o", "R$ 1.234,50"]);
    assert_eq!(table.numbers, [false, true]);
    let wide: Vec<u8> = "\u{feff}a\u{e7}\u{e3}o\r\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let log = read("saida.txt", &wide);
    assert_eq!(
        (log.kind, log.text.as_str()),
        (Kind::Text, "a\u{e7}\u{e3}o\r\n")
    );
    assert_eq!(log.encoding.label(), "UTF-16 LE");
    // A picture of a few bytes that says it is of gigabytes is not opened.
    let mut huge = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    huge.extend(40_000_u32.to_be_bytes());
    huge.extend(40_000_u32.to_be_bytes());
    huge.extend([8, 6, 0, 0, 0]);
    huge.extend(crc(&huge[12..]).to_be_bytes());
    huge.extend(b"\0\0\0\0IDAT");
    huge.extend(crc(b"IDAT").to_be_bytes());
    let huge = read("huge.png", &huge);
    assert_eq!(huge.pixels, Some((40_000, 40_000)));
    assert!(huge.image.is_none());
    let page = read("a.md", "\u{feff}# Plano\n\n- [ ] Um\n".as_bytes());
    assert!(matches!(
        &page.blocks[0],
        ikore_editor::rich::Block::Heading { text, .. } if text.text == "Plano"
    ));
    let ikore_editor::rich::Block::List { items, .. } = &page.blocks[1] else {
        panic!("{:?}", page.blocks);
    };
    let ticked = ikore_editor::rich::toggle_task(&page.text, items[0].at);
    assert_eq!(ticked.as_deref(), Some("\u{feff}# Plano\n\n- [x] Um\n"));
}

/// Every capture opens without a panic.
#[gpui::test]
fn every_capture_opens(cx: &mut TestAppContext) {
    for shot in Shot::all() {
        let (model, visual) = open(cx, shot);
        assert_eq!(
            model.read_with(visual, |m, _| m.active_view()),
            AppView::Workspace
        );
        assert!(there(visual, "ws-screen"), "{}", shot.id());
    }
}

/// A tree of 12,000 files draws only what is in view (`ADR-039`).
#[gpui::test]
fn twelve_thousand_files_stay_virtual(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Many);
    let rows = model.read_with(visual, |m, _| m.workspace_v4.rows.len());
    assert!(model.read_with(visual, |m, _| m.workspace_v4.project_files) > 12_000);
    assert!(rows < 200, "closed folders keep their files out: {rows}");
    model.update(visual, |m, cx| {
        for part in ["bench", "bench/frames", "bench/frames/part_00"] {
            m.ws_toggle_folder(crate::workspace_v4::Root::Project, part.into(), cx);
        }
    });
    visual.run_until_parked();
    assert!(model.read_with(visual, |m, _| m.workspace_v4.rows.len()) > 500);
    assert!(there(
        visual,
        "ws-file:bench/frames/part_00/frame_00000.json"
    ));
    assert!(!there(
        visual,
        "ws-file:bench/frames/part_00/frame_00499.json"
    ));
}

/// Mixed line endings and an empty first line must survive the trip through
/// the real Workspace selection and the window clipboard.
#[gpui::test]
fn appearance_source_copies_original_bytes_after_reverse_drag_and_select_all(
    cx: &mut TestAppContext,
) {
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::workspace_v4::pick::{Picked, Spot};
    use ikore_core::workspace_reading::ProjectFile;
    let _guard = crate::theme::ThemeTestGuard::new();
    let (model, visual) = open(cx, Shot::Code);
    let key = FileKey::project(CAMERA);
    let selected = "\r\n\tIl1 O0 rn m \u{e7}\u{e3} e\u{301} {} [] () 😀 漢字 !=\n\tidentifier_";
    let text = format!("{selected}{}\r\n", "x".repeat(4096));
    let doc = std::sync::Arc::new(crate::workspace_v4::files::read(
        key.clone(),
        ProjectFile {
            size: text.len() as u64,
            modified_ms: 0,
            revision: "original".into(),
            bytes: text.as_bytes().to_vec(),
        },
    ));
    model.update(visual, |m, _| {
        m.workspace_v4.docs.insert(key.clone(), doc);
    });
    for profile in &PROFILES {
        model.update(visual, |m, cx| {
            profiles::set_active(Look {
                profile,
                mode: crate::theme::ThemeMode::Light,
            });
            m.workspace_v4.picked = Some(Picked {
                key: key.clone(),
                from: Spot {
                    row: 2,
                    piece: 0,
                    at: "\tidentifier_".len(),
                },
                to: Spot::default(),
                dragging: false,
            });
            assert!(m.ws_copy_picked(cx));
        });
        assert_eq!(
            visual
                .read_from_clipboard()
                .and_then(|i| i.text())
                .as_deref(),
            Some(selected)
        );
        model.update(visual, |m, cx| {
            assert!(m.ws_pick_all(cx));
            assert!(m.ws_copy_picked(cx));
        });
        assert_eq!(
            visual
                .read_from_clipboard()
                .and_then(|i| i.text())
                .as_deref(),
            Some(text.as_str())
        );
    }
}

#[gpui::test]
fn appearance_workspace_keeps_the_dirty_editor_and_the_tab_hit_areas(cx: &mut TestAppContext) {
    use crate::appearance::{
        profiles::{Look, PROFILES},
        service,
    };
    let _guard = crate::theme::ThemeTestGuard::new();
    let (model, visual) = open(cx, Shot::Demo);
    visual.simulate_resize(size(px(1280.), px(800.)));
    visual.run_until_parked();
    click(visual, "ws-edit");
    let draft = "draft\tIl1 e\u{301} 🦀\r\nlocal only\r\n";
    type_over(&model, visual, draft);
    let identity = |visual: &VisualTestContext| {
        model.read_with(visual, |m, cx| {
            let edit = m.workspace_v4.editing.as_ref().expect("same editor");
            let field = edit.editor.read(cx);
            (
                edit.editor.entity_id(),
                field.edit_generation(),
                field.buffer.selection(),
                m.workspace_v4.current.clone(),
                m.workspace_v4.tabs.len(),
            )
        })
    };
    let before = identity(visual);
    let boxes = |v: &mut VisualTestContext| {
        ["ws-tabs", "ws-tab-close:0", "ws-editor", "ws-explorer"]
            .map(|id| v.debug_bounds(id).expect(id))
    };
    let positions = boxes(visual);
    for profile in &PROFILES {
        for mode in [
            crate::theme::ThemeMode::Light,
            crate::theme::ThemeMode::Dark,
        ] {
            model.update(visual, |_, cx| {
                service::show_for_qa(Look { profile, mode }, cx)
            });
            visual.run_until_parked();
            assert_eq!(identity(visual), before);
            assert_eq!(typed_now(&model, visual).as_deref(), Some(draft));
            assert_eq!(positions, boxes(visual), "{} {mode:?}", profile.id());
        }
    }
}

#[gpui::test]
fn appearance_source_selection_shot_copies_the_visible_code(cx: &mut TestAppContext) {
    let shot = Shot::parse("4d4-selection").expect("source selection capture");
    let (model, visual) = open(cx, shot);
    model.update(visual, |m, cx| assert!(m.ws_copy_picked(cx)));
    let text = visual
        .read_from_clipboard()
        .and_then(|v| v.text())
        .expect("text");
    assert!(text.starts_with("//! The canvas camera"));
    assert!(text.ends_with("use gpui::{point, Pixels, Point};"));
    assert_eq!(text.lines().count(), 4);
}
