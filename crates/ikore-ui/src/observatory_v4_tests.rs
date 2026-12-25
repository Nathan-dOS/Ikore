#![allow(
    clippy::unwrap_used,
    reason = "Interface tests fail at once when an element is not on screen"
)]
//! The Observatory in a window (`4D1`), over the Sky of the prototype: a note that opens and
//! gives the place back, its Stars, the search, what an execution read, another branch, another
//! project, the load of a project and the ways to and from the other screens.

use std::sync::Arc;

use gpui::{
    Entity, Modifiers, MouseButton, ScrollDelta, ScrollWheelEvent, TestAppContext,
    VisualTestContext, point, px, size,
};

use ikore_core::sky_survey::NoteChange;

use crate::app_model::{AppModel, AppView};
use crate::motion::MotionTestGuard;
use crate::observatory_v4::charge::Stage;
use crate::observatory_v4::demo::{DemoBackend, Loading, PROJECT, RUN, STORE, Sky, ZOOM};
use crate::observatory_v4::flight::Camera;
use crate::observatory_v4::shots::Shot;
use crate::observatory_v4::{Hover, ObservatoryV4, PanelTab};

fn open(
    cx: &mut TestAppContext,
    shot: Shot,
    width: f32,
    height: f32,
) -> (Entity<AppModel>, &mut VisualTestContext) {
    cx.update(crate::shell::register_navigation_keybindings);
    cx.update(crate::text_input::register_text_input_keybindings);
    let (model, visual) = cx.add_window_view(|_, cx| {
        let mut model = AppModel::new_for_test(cx);
        crate::visual_qa::seed_offline_shell_fixture(&mut model, cx);
        model.projects_sidebar.open = false;
        model.set_context_rail_collapsed(false, cx);
        model.open_observatory_shot(shot, cx);
        model
    });
    visual.simulate_resize(size(px(width), px(height)));
    settle(&model, visual);
    model.update(visual, |model, cx| model.place_observatory_shot(shot, cx));
    settle(&model, visual);
    (model, visual)
}

/// Draws a few frames: what is measured in one is placed in the next.
fn settle(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    for _ in 0..4 {
        model.update(visual, |_, cx| cx.notify());
        visual.run_until_parked();
    }
}

/// Everything that is on its way gets there.
fn land(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    model.update(visual, |model, _| model.observatory_v4.settle());
    settle(model, visual);
}

fn moving(on: bool) -> MotionTestGuard {
    let guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(!on));
    guard
}

fn leak(selector: String) -> &'static str {
    Box::leak(selector.into_boxed_str())
}

fn there(visual: &mut VisualTestContext, selector: impl Into<String>) -> bool {
    visual.debug_bounds(leak(selector.into())).is_some()
}

fn click(model: &Entity<AppModel>, visual: &mut VisualTestContext, selector: impl Into<String>) {
    let selector = leak(selector.into());
    let place = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not on screen"));
    let window = visual.update(|window, _| window.viewport_size());
    assert!(
        place.center().y < window.height && place.center().x < window.width,
        "{selector} is out of the window: {place:?}"
    );
    visual.simulate_click(place.center(), Modifiers::default());
    settle(model, visual);
}

fn press(model: &Entity<AppModel>, visual: &mut VisualTestContext, keys: &str) {
    visual.simulate_keystrokes(keys);
    settle(model, visual);
}

fn sky<T>(
    model: &Entity<AppModel>,
    visual: &VisualTestContext,
    read: impl FnOnce(&ObservatoryV4) -> T,
) -> T {
    model.read_with(visual, |model, _| read(&model.observatory_v4))
}

fn camera(model: &Entity<AppModel>, visual: &VisualTestContext) -> Camera {
    sky(model, visual, |state| state.pilot.camera)
}

fn stage(model: &Entity<AppModel>, visual: &VisualTestContext) -> Stage {
    model.read_with(visual, |model, _| model.charge_stage())
}

/// Where a note is on the window.
fn place_of(
    model: &Entity<AppModel>,
    visual: &VisualTestContext,
    note: usize,
) -> gpui::Point<gpui::Pixels> {
    sky(model, visual, |state| {
        let galaxy = state.galaxy.clone().unwrap();
        let [x, y] = state
            .pilot
            .camera
            .to_screen(galaxy.notes[note].at, state.screen());
        state.bounds.get().origin + point(px(x), px(y))
    })
}

/// A bright note with nothing else near, which a click finds.
fn alone(model: &Entity<AppModel>, visual: &VisualTestContext) -> usize {
    sky(model, visual, |state| {
        let galaxy = state.galaxy.clone().unwrap();
        let screen = state.screen();
        let at = |note: usize| state.pilot.camera.to_screen(galaxy.notes[note].at, screen);
        let all: Vec<usize> = state.seen.iter().map(|seen| seen.note).collect();
        all.iter()
            .copied()
            .find(|note| {
                let [x, y] = at(*note);
                galaxy.notes[*note].stars.len() > 3
                    && x > 300.0
                    && x < screen[0] - 200.0
                    && y > 80.0
                    && y < screen[1] - 80.0
                    && all.iter().all(|other| {
                        let [a, b] = at(*other);
                        other == note || (a - x).hypot(b - y) > 26.0
                    })
            })
            .unwrap()
    })
}

/// The places of a third of the captures, each in the three sizes.
fn draws_every_place(cx: &mut TestAppContext, third: usize) {
    let _motion = moving(false);
    for shot in Shot::all().skip(third).step_by(3) {
        // A window of its own: what was drawn once keeps its place in a test window.
        let (model, visual) = open(cx, shot, 1440.0, 900.0);
        let place = match shot {
            Shot::Files => "observatory-files",
            Shot::Consent | Shot::Empty | Shot::Loading | Shot::Error => "observatory-empty",
            _ => "observatory-counts",
        };
        for (width, height) in [(1440.0, 900.0), (1280.0, 800.0), (1000.0, 680.0)] {
            visual.simulate_resize(size(px(width), px(height)));
            settle(&model, visual);
            let view = model.read_with(visual, |model, _| model.active_view());
            assert_eq!(view, AppView::Vault, "{}", shot.id());
            assert!(there(visual, place), "{} draws {place}", shot.id());
        }
    }
}

#[gpui::test]
fn every_place_draws_at_every_size_first_third(cx: &mut TestAppContext) {
    draws_every_place(cx, 0);
}

#[gpui::test]
fn every_place_draws_at_every_size_second_third(cx: &mut TestAppContext) {
    draws_every_place(cx, 1);
}

#[gpui::test]
fn every_place_draws_at_every_size_last_third(cx: &mut TestAppContext) {
    draws_every_place(cx, 2);
}

#[gpui::test]
fn a_note_opens_with_a_click_and_escape_gives_the_place_back(cx: &mut TestAppContext) {
    let _motion = moving(true);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    let before = camera(&model, visual);
    let note = alone(&model, visual);
    let place = place_of(&model, visual, note);
    visual.simulate_click(place, Modifiers::default());
    settle(&model, visual);
    assert_eq!(sky(&model, visual, ObservatoryV4::open_note), Some(note));
    assert!(
        sky(&model, visual, |state| state.pilot.flight.is_some()),
        "the camera flies there"
    );
    land(&model, visual);
    assert!(camera(&model, visual).k > before.k * 4.0);
    assert!(there(visual, "sky-crumb:note"));

    // A Star of it, and out one step at a time.
    let star = sky(&model, visual, |state| {
        let galaxy = state.galaxy.clone().unwrap();
        format!("sky-star:{}", galaxy.notes[note].stars[0].id)
    });
    click(&model, visual, star);
    assert_eq!(sky(&model, visual, |state| state.star), Some(0));
    assert_eq!(sky(&model, visual, |state| state.panel_tab), PanelTab::Star);
    press(&model, visual, "escape");
    assert_eq!(sky(&model, visual, |state| state.star), None);
    press(&model, visual, "escape");
    land(&model, visual);
    assert_eq!(sky(&model, visual, ObservatoryV4::open_note), None);
    let after = camera(&model, visual);
    assert!(
        (after.at[0] - before.at[0]).abs() < 0.01,
        "{after:?} {before:?}"
    );
    assert!((after.k - before.k).abs() < 0.0001);
}

#[gpui::test]
fn with_reduced_motion_the_camera_is_there_at_once(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1280.0, 800.0);
    let before = camera(&model, visual);
    click(&model, visual, "sky-first-broken");
    assert!(sky(&model, visual, |state| state.pilot.flight.is_none()));
    assert!(camera(&model, visual).k > before.k);
    press(&model, visual, "escape");
    assert_eq!(camera(&model, visual), before);
}

#[gpui::test]
fn the_keys_of_the_screen_answer_after_a_click_in_the_panel(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    click(&model, visual, "sky-region:crates/ikore-core");
    let near = camera(&model, visual);
    press(&model, visual, "+");
    land(&model, visual);
    let whole = sky(&model, visual, ObservatoryV4::whole_scale);
    press(&model, visual, "0");
    let far = camera(&model, visual);
    assert!((far.k - whole).abs() < 0.0001 && near.k > far.k);
    press(&model, visual, "right");
    assert!(camera(&model, visual).at[0] > far.at[0]);

    click(&model, visual, "sky-first-broken");
    press(&model, visual, "right");
    let first = sky(&model, visual, |state| state.star);
    press(&model, visual, "right");
    let second = sky(&model, visual, |state| state.star);
    assert!(first.is_some() && second.is_some() && first != second);
    press(&model, visual, "left");
    assert_eq!(sky(&model, visual, |state| state.star), first);
}

#[gpui::test]
fn the_search_points_at_what_was_found(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    press(&model, visual, "/");
    visual.simulate_input("quota");
    settle(&model, visual);
    assert!(there(visual, "sky-found:0"));
    let hits = sky(&model, visual, |state| state.search.hits.len());
    assert!(hits > 0);
    // The first is the region, and the next ones are notes.
    press(&model, visual, "down");
    press(&model, visual, "enter");
    let title = sky(&model, visual, |state| {
        let galaxy = state.galaxy.clone().unwrap();
        galaxy.notes[state.open_note().unwrap()].title.clone()
    });
    assert!(title.to_lowercase().contains("quota"), "{title}");
    assert!(sky(&model, visual, |state| state.search.query.is_empty()));

    press(&model, visual, "/");
    visual.simulate_input("nothing is called this");
    settle(&model, visual);
    assert!(there(visual, "sky-search-hint"));
    press(&model, visual, "escape");
    assert!(sky(&model, visual, |state| state.search.query.is_empty()));
    assert!(
        sky(&model, visual, ObservatoryV4::open_note).is_some(),
        "the note stays open"
    );
}

#[gpui::test]
fn a_run_of_the_sidebar_shows_what_it_read(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    let choose = |model: &Entity<AppModel>, visual: &mut VisualTestContext, id: &str| {
        let id = id.to_owned();
        model.update(visual, |model, cx| {
            let kind = ikore_core::persistence_service::SessionKind::Pipeline;
            model.open_sidebar_session(PROJECT, kind, id, None, cx);
        });
        settle(model, visual);
    };
    choose(&model, visual, RUN);
    assert_eq!(
        sky(&model, visual, |state| state.reader().map(|r| r.id.clone())),
        Some(RUN.to_owned())
    );
    assert_eq!(
        model.read_with(visual, |model, _| model.active_view()),
        AppView::Vault
    );
    assert!(there(visual, "sky-reading"));
    // One that read nothing is said, and the screen stays as it is.
    choose(&model, visual, "exec-57");
    assert_eq!(
        sky(&model, visual, |state| state.reader().map(|r| r.id.clone())),
        Some(RUN.to_owned())
    );
    let said = model.read_with(visual, |model, _| {
        let history = model.notifications.queue.history();
        history
            .iter()
            .any(|notice| notice.message.contains("No reading of the Sky"))
    });
    assert!(said);
    click(&model, visual, "sky-reading-clear");
    assert!(sky(&model, visual, |state| state.reading.is_none()));
}

#[gpui::test]
fn what_was_read_leads_to_the_canvas_of_its_pipeline(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Reading, 1440.0, 900.0);
    click(&model, visual, "sky-reading-canvas");
    assert_eq!(
        model.read_with(visual, |model, _| model.active_view()),
        AppView::Agents
    );
}

#[gpui::test]
fn from_the_block_of_an_agent_to_what_it_read_and_back(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    model.update_in(visual, |model, window, cx| {
        model.jump_from_block("implementation", "tests", Some(AppView::Vault), window, cx);
    });
    settle(&model, visual);
    assert_eq!(
        sky(&model, visual, |state| state.reader().map(|r| r.id.clone())),
        Some(RUN.to_owned())
    );
    click(&model, visual, "observatory-visit");
    model.read_with(visual, |model, _| {
        assert_eq!(model.active_view(), AppView::Agents);
        assert!(model.observatory_v4.visit.is_none());
        assert!(model.observatory_v4.reading.is_none());
    });
}

#[gpui::test]
fn a_question_about_a_note_begins_with_the_note_and_is_not_sent(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Note, 1440.0, 900.0);
    let (title, path) = sky(&model, visual, |state| {
        let galaxy = state.galaxy.clone().unwrap();
        let note = &galaxy.notes[state.open_note().unwrap()];
        (note.title.clone(), note.path.clone())
    });
    click(&model, visual, "sky-note-ask");
    model.read_with(visual, |model, _| {
        // Without a model to answer it, the app goes to where one is chosen, and keeps no
        // message for a conversation about something else.
        assert_eq!(model.active_view(), AppView::Chat);
        assert!(model.companion_dock.pending_text.is_none());
    });
    let about = sky(&model, visual, |state| {
        let galaxy = state.galaxy.clone().unwrap();
        let note = galaxy.notes.iter().find(|note| note.path == path).unwrap();
        crate::observatory_v4::nav::about_note(&galaxy.name, note)
    });
    assert!(about.contains(&title) && about.contains(&format!("observatory/{path}")));
    assert!(about.ends_with(":\n\n"), "the question goes under it");
}

#[gpui::test]
fn the_list_of_projects_says_how_charted_each_one_is(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.projects_sidebar.open = true;
        cx.notify();
    });
    settle(&model, visual);
    for project in [PROJECT, STORE, "proj-docs"] {
        assert!(there(visual, format!("sidebar-sky:{project}")), "{project}");
    }
    let (own, there_too) = sky(&model, visual, |state| {
        (
            state.charted_of(PROJECT),
            state.galaxy.as_ref().unwrap().charted(),
        )
    });
    assert!(own.is_some());
    assert_eq!(own, there_too, "the list and the panel say the same");
    let words = |visual: &VisualTestContext, branch: &str| {
        sky(&model, visual, |state| state.branch_words(PROJECT, branch))
    };
    let told = words(visual, ZOOM);
    assert_eq!(
        words(visual, "fix/quota-retry").as_deref(),
        Some("same notes")
    );
    assert_eq!(words(visual, "nobody-knows"), None);

    // Looking at another branch, which nobody measured, takes nothing from the project.
    click(&model, visual, format!("sidebar-branch:{PROJECT}:{ZOOM}"));
    assert!(sky(&model, visual, |state| state.branch.is_some()));
    assert_eq!(
        sky(&model, visual, |state| state.charted_of(PROJECT)),
        there_too
    );
    // And the list counted what that Sky marks.
    let marked = sky(&model, visual, |state| {
        let galaxy = state.galaxy.as_ref().unwrap();
        let differ = |note: &&crate::observatory_v4::chart::Note| note.change != NoteChange::Same;
        galaxy.notes.iter().filter(differ).count() + galaxy.gone
    });
    assert!(marked > 0);
    assert_eq!(told, Some(format!("{marked} notes changed")));
}

#[gpui::test]
fn the_list_is_read_from_the_core_and_again_when_it_changes(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Empty, 1440.0, 900.0);
    assert!(sky(&model, visual, |state| state.demo.is_none()));
    let words = |visual: &VisualTestContext, project: &str, branch: Option<&str>| {
        model.read_with(visual, |model, _| model.sky_words_of_list(project, branch))
    };
    assert_eq!(
        words(visual, PROJECT, None),
        None,
        "nobody asks for a list that is not on screen"
    );
    model.update(visual, |model, cx| {
        let backend = DemoBackend::new(Loading::Ready, false).charted(0.314);
        model.observatory_v4.backend = Some(Arc::new(backend));
        model.projects_sidebar.open = true;
        cx.notify();
    });
    settle(&model, visual);
    assert_eq!(words(visual, PROJECT, None).as_deref(), Some("31%"));
    assert_eq!(
        words(visual, PROJECT, Some(ZOOM)).as_deref(),
        Some("1 note changed")
    );
    // One that could not be read says nothing, and takes nothing from the others.
    assert_eq!(words(visual, STORE, None), None);

    model.update(visual, |model, cx| {
        let branches = model
            .projects_sidebar
            .branches_by_project
            .get_mut(PROJECT)
            .unwrap();
        let mut other = branches.last().unwrap().clone();
        other.name = "feat/just-made".into();
        branches.push(other);
        cx.notify();
    });
    settle(&model, visual);
    assert_eq!(
        words(visual, PROJECT, Some("feat/just-made")).as_deref(),
        Some("1 note changed")
    );
}

#[gpui::test]
fn the_other_screens_keep_their_own_words_in_the_list(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.projects_sidebar.open = true;
        model.show_view_for_benchmark(AppView::Logs, cx);
    });
    settle(&model, visual);
    assert!(there(visual, format!("sidebar-project:{PROJECT}")));
    model.read_with(visual, |model, _| {
        assert_eq!(model.sky_words_of_list(PROJECT, Some(ZOOM)), None);
    });
}

#[gpui::test]
fn the_panel_holds_still_while_the_agent_goes_on_reading(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Reading, 1440.0, 900.0);
    let top = |visual: &mut VisualTestContext, selector: &str| {
        f32::from(
            visual
                .debug_bounds(leak(selector.to_owned()))
                .unwrap()
                .top(),
        )
    };
    let read_one_more = |visual: &mut VisualTestContext| {
        model.update(visual, |model, cx| {
            let state = &mut model.observatory_v4;
            let galaxy = state.galaxy.clone().unwrap();
            let id = state.reader().unwrap().id.clone();
            let readers = std::rc::Rc::make_mut(&mut state.readers);
            let reader = readers.iter_mut().find(|reader| reader.id == id).unwrap();
            let new = galaxy
                .notes
                .iter()
                .find(|note| reader.marks.iter().all(|mark| mark.note != note.id))
                .unwrap();
            let mut mark = reader.marks.last().unwrap().clone();
            mark.note = new.id.clone();
            reader.marks.push(mark);
            state.read_again();
            cx.notify();
        });
        settle(&model, visual);
    };
    // The pointer rests on what is under the list.
    let place = visual.debug_bounds("sky-load-rest").unwrap().center();
    visual.simulate_mouse_move(place, None, Modifiers::default());
    settle(&model, visual);
    let before = top(visual, "sky-load-rest");
    let rows = sky(&model, visual, |state| state.reader().unwrap().marks.len());
    for _ in 0..6 {
        read_one_more(visual);
        assert_eq!(top(visual, "sky-load-rest"), before);
    }
    let after = sky(&model, visual, |state| state.reader().unwrap().marks.len());
    assert_eq!(after, rows + 6, "and the list did grow");
    // The tenth is as tall as the first: its number does not break in two.
    let height = |visual: &mut VisualTestContext, place: usize| {
        let note = sky(&model, visual, |state| {
            let reader = state.reader().unwrap();
            reader.marks[place].note.clone()
        });
        let row = visual.debug_bounds(leak(format!("sky-read:{note}")));
        f32::from(row.unwrap().size.height)
    };
    assert!(after > 10);
    assert_eq!(height(visual, after - 1), height(visual, 0));
    // Back over the Sky, the place is still kept.
    visual.simulate_mouse_move(point(px(700.0), px(400.0)), None, Modifiers::default());
    settle(&model, visual);
    read_one_more(visual);
    assert_eq!(top(visual, "sky-load-rest"), before);
}

#[gpui::test]
fn the_wheel_over_the_palette_never_moves_the_sky(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    let wheel = |visual: &mut VisualTestContext, y: f32| {
        visual.simulate_event(ScrollWheelEvent {
            position: point(px(720.0), px(y)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
            ..Default::default()
        });
        settle(&model, visual);
    };
    let goal = |visual: &VisualTestContext| sky(&model, visual, |state| state.goal().k);
    let before = goal(visual);
    model.update_in(visual, |model, window, cx| {
        model.open_command_palette(window, cx);
    });
    settle(&model, visual);
    let list = visual.debug_bounds("command-palette-list").unwrap();
    // Over the list, past its end, and beside the palette.
    for y in [
        f32::from(list.center().y),
        f32::from(list.center().y),
        820.0,
    ] {
        wheel(visual, y);
        assert_eq!(goal(visual), before);
    }
    model.update_in(visual, |model, window, cx| {
        model.close_command_palette(true, window, cx);
    });
    settle(&model, visual);
    wheel(visual, 500.0);
    assert!(goal(visual) < before, "without it, the wheel zooms again");
}

#[gpui::test]
fn another_branch_is_only_looked_at(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    assert!(there(visual, "sky-load-rest") && there(visual, "sky-repair"));
    model.update(visual, |model, cx| {
        model.inspected_branch = Some(ZOOM.into());
        cx.notify();
    });
    settle(&model, visual);
    assert_eq!(
        sky(&model, visual, |state| state
            .galaxy
            .as_ref()
            .unwrap()
            .branch
            .clone()),
        Some(ZOOM.to_owned())
    );
    assert!(there(visual, "observatory-banner"));
    click(&model, visual, "observatory-own-branch");
    let back = sky(&model, visual, |state| {
        let galaxy = state.galaxy.clone().unwrap();
        (state.branch.clone(), galaxy.branch.clone())
    });
    assert_eq!(back, (None, None));
}

/// An element that was ever drawn keeps its place in a test window, so what must not be there is
/// looked for in a window that opens on it.
#[gpui::test]
fn nothing_of_another_branch_can_be_changed(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Branch, 1440.0, 900.0);
    assert!(there(visual, "observatory-banner"));
    for changes in ["sky-load-rest", "sky-repair", "sky-chart"] {
        assert!(!there(visual, changes), "{changes}");
    }
    assert!(!there(visual, "sky-coverage-label"), "nobody measured it");
    click(&model, visual, "sky-first-broken");
    for changes in ["sky-note-repair", "sky-note-edit", "sky-note-code"] {
        assert!(!there(visual, changes), "{changes}");
    }
}

#[gpui::test]
fn one_load_goes_on_at_a_time(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (_, visual) = open(cx, Shot::Sample, 1440.0, 900.0);
    assert!(there(visual, "charge-pause") && there(visual, "charge-stop"));
    let bar = visual.debug_bounds("charge-bar").unwrap();
    let card = visual.debug_bounds("charge-card").unwrap();
    assert!(
        bar.size.height >= px(4.0) && bar.size.width > card.size.width * 0.8,
        "{bar:?} in {card:?}"
    );
    assert!(!there(visual, "sky-load-rest") && !there(visual, "sky-chart"));
}

#[gpui::test]
fn a_symbol_that_was_renamed_takes_its_new_name(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    let overview = crate::sky::tests::populated_overview();
    let backend = Arc::new(crate::sky::tests::FakeSkyBackend::new(overview));
    model.update(visual, |model, _| {
        model.set_sky_backend_for_test(backend.clone());
    });
    let (note, star, id) = sky(&model, visual, |state| {
        let galaxy = state.galaxy.clone().unwrap();
        galaxy
            .notes
            .iter()
            .enumerate()
            .find_map(|(note, known)| {
                let mut stars = known.stars.iter().enumerate();
                let (place, star) = stars.find(|(_, star)| star.renamed_to.is_some())?;
                Some((note, place, star.id.clone()))
            })
            .unwrap()
    });
    model.update(visual, |model, cx| {
        model.open_sky_note(note, cx);
        model.choose_sky_star(Some(star), cx);
    });
    settle(&model, visual);
    click(&model, visual, "sky-star-rename");
    let calls = backend.calls.lock().unwrap();
    assert_eq!(calls.symbol_updates.len(), 1);
    assert_eq!(calls.symbol_updates[0].star_id, id);
}

#[gpui::test]
fn another_project_is_another_galaxy_and_each_keeps_its_place(cx: &mut TestAppContext) {
    let _motion = moving(true);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    let go = |model: &Entity<AppModel>, visual: &mut VisualTestContext, project: &str| {
        let project = project.to_owned();
        model.update(visual, |model, cx| {
            model.workspace.update(cx, |workspace, _| {
                workspace.project_id = Some(project.into());
            });
            cx.notify();
        });
        settle(model, visual);
    };
    model.update(visual, |model, cx| {
        model.observatory_v4.zoom_by(1.8, Some([500.0, 200.0]));
        cx.notify();
    });
    land(&model, visual);
    // Lets the pull of the wheel end where it was going.
    for _ in 0..80 {
        std::thread::sleep(std::time::Duration::from_millis(4));
        model.update(visual, |_, cx| cx.notify());
        visual.run_until_parked();
    }
    let place = camera(&model, visual);
    go(&model, visual, STORE);
    assert!(
        sky(&model, visual, |state| state.travel.is_some()),
        "the camera travels between the two"
    );
    land(&model, visual);
    land(&model, visual);
    assert_eq!(
        sky(&model, visual, |state| state
            .galaxy
            .as_ref()
            .unwrap()
            .project
            .clone()),
        STORE
    );
    assert!(sky(&model, visual, |state| state.travel.is_none()));
    go(&model, visual, PROJECT);
    land(&model, visual);
    land(&model, visual);
    let back = camera(&model, visual);
    assert!((back.at[0] - place.at[0]).abs() < 1.0, "{back:?} {place:?}");
    assert!((back.k - place.k).abs() < 0.01);
}

#[gpui::test]
fn the_pointer_moves_the_sky_and_the_wheel_gets_closer(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    let before = camera(&model, visual);
    let area = visual.debug_bounds("observatory-sky").unwrap();
    let from = area.center();
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for step in 1..5 {
        let to = from + point(px(step as f32 * 20.0), px(0.0));
        visual.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    }
    visual.simulate_mouse_up(
        from + point(px(80.0), px(0.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    settle(&model, visual);
    let moved = camera(&model, visual);
    assert!(moved.at[0] < before.at[0] - 10.0, "{moved:?} {before:?}");
    assert_eq!(sky(&model, visual, ObservatoryV4::open_note), None);

    visual.simulate_event(ScrollWheelEvent {
        position: from,
        delta: ScrollDelta::Pixels(point(px(0.0), px(240.0))),
        ..Default::default()
    });
    land(&model, visual);
    assert!(camera(&model, visual).k > moved.k);
}

#[gpui::test]
fn the_name_of_a_region_is_a_way_to_it(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    let place = sky(&model, visual, |state| {
        let labels = state.labels.borrow().clone();
        let names = labels
            .iter()
            .filter(|label| matches!(label.names, Hover::Region(_)));
        let middle = names.map(|label| {
            let [left, top, right, bottom] = label.area;
            [(left + right) * 0.5, (top + bottom) * 0.5]
        });
        // A note over a name wins over it: any name that is free will do.
        let free = |place: &[f32; 2]| matches!(state.hit(*place), Some(Hover::Region(_)));
        let [x, y] = middle.into_iter().find(free).unwrap();
        state.bounds.get().origin + point(px(x), px(y))
    });
    let before = camera(&model, visual);
    visual.simulate_click(place, Modifiers::default());
    settle(&model, visual);
    assert!(camera(&model, visual).k > before.k);
}

#[gpui::test]
fn the_rest_is_counted_measured_and_loaded_with_a_yes(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    assert_eq!(stage(&model, visual), Stage::Ready);
    click(&model, visual, "sky-load-rest");
    assert!(matches!(stage(&model, visual), Stage::Count(_)));
    assert!(there(visual, "charge-sample"));
    click(&model, visual, "charge-sample");
    assert!(matches!(stage(&model, visual), Stage::Sample { .. }));
    click(&model, visual, "charge-pause");
    assert!(matches!(stage(&model, visual), Stage::Paused { .. }));
    click(&model, visual, "charge-resume");
    assert!(matches!(stage(&model, visual), Stage::Sample { .. }));
    // Stopping asks once more.
    click(&model, visual, "charge-stop");
    assert!(there(visual, "charge-stop-yes"));
    click(&model, visual, "charge-stop-no");
    click(&model, visual, "charge-stop");
    click(&model, visual, "charge-stop-yes");
    assert_eq!(stage(&model, visual), Stage::Ready);
}

#[gpui::test]
fn the_measure_waits_for_a_yes_with_its_limits(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Confirm, 1440.0, 900.0);
    assert!(matches!(stage(&model, visual), Stage::Confirm(_)));
    click(&model, visual, "charge-ceiling:once");
    click(&model, visual, "charge-quota");
    let charge = sky(&model, visual, |state| {
        state.charge.reading.clone().unwrap().charge.unwrap()
    });
    assert!(charge.may_exceed_quota && charge.token_ceiling.is_some());
    click(&model, visual, "charge-confirm");
    assert!(matches!(stage(&model, visual), Stage::Layer(_)));
}

#[gpui::test]
fn a_load_out_of_the_main_branch_warns_first(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    model.update(visual, |model, _| {
        let backend = DemoBackend::new(Loading::Ready, false).aside("fix/quota-retry");
        model.observatory_v4.backend = Some(Arc::new(backend));
    });
    click(&model, visual, "sky-load-rest");
    click(&model, visual, "charge-sample");
    assert!(matches!(stage(&model, visual), Stage::Branch(_)));
    click(&model, visual, "charge-branch-cancel");
    assert!(
        matches!(stage(&model, visual), Stage::Count(_)),
        "nothing started"
    );
    click(&model, visual, "charge-sample");
    click(&model, visual, "charge-branch-here");
    assert!(matches!(stage(&model, visual), Stage::Sample { .. }));
}

#[gpui::test]
fn a_project_with_code_begins_in_one_of_three_ways(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Consent, 1440.0, 900.0);
    for way in ["none", "gradual", "whole"] {
        assert!(there(visual, format!("onboarding:empty:{way}")), "{way}");
    }
    click(&model, visual, "onboarding:empty:whole");
    assert!(matches!(stage(&model, visual), Stage::Sample { .. }));
}

#[gpui::test]
fn who_said_no_sees_it_and_may_choose_again(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Consent, 1440.0, 900.0);
    click(&model, visual, "onboarding:empty:none");
    assert_eq!(stage(&model, visual), Stage::Consent);
    click(&model, visual, "onboarding-again:observatory");
    click(&model, visual, "onboarding:empty:gradual");
    // It is kept by the core, and not only on this screen.
    assert_eq!(stage(&model, visual), Stage::Ready);
}

#[gpui::test]
fn without_the_panel_a_load_can_still_be_answered(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Confirm, 1000.0, 680.0);
    // The button is only there while the panel is not.
    click(&model, visual, "observatory-aside");
    click(&model, visual, "charge-confirm");
    assert!(matches!(stage(&model, visual), Stage::Layer(_)));
}

#[gpui::test]
fn who_comes_back_by_the_rail_has_no_block_to_go_back_to(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    model.update_in(visual, |model, window, cx| {
        model.jump_from_block("implementation", "tests", Some(AppView::Vault), window, cx);
    });
    settle(&model, visual);
    assert!(sky(&model, visual, |state| state.visit.is_some()));
    model.update(visual, |model, cx| {
        model.select_view(AppView::Logs, cx);
        model.select_view(AppView::Vault, cx);
    });
    settle(&model, visual);
    assert!(sky(&model, visual, |state| state.visit.is_none()));
}

#[gpui::test]
fn a_change_of_heart_on_the_way_mixes_no_project_with_another(cx: &mut TestAppContext) {
    let _motion = moving(true);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    let place = camera(&model, visual);
    for project in [STORE, PROJECT] {
        model.update(visual, |model, cx| {
            model.workspace.update(cx, |workspace, _| {
                workspace.project_id = Some(project.into());
            });
            cx.notify();
        });
        visual.run_until_parked();
    }
    land(&model, visual);
    land(&model, visual);
    let galaxy = sky(&model, visual, |state| state.galaxy.clone().unwrap());
    assert_eq!(galaxy.project, PROJECT);
    let back = camera(&model, visual);
    assert!((back.at[0] - place.at[0]).abs() < 1.0, "{back:?} {place:?}");
    // The other one was never seen, so it has no place of its own yet.
    model.update(visual, |model, cx| {
        model.workspace.update(cx, |workspace, _| {
            workspace.project_id = Some(STORE.into());
        });
        cx.notify();
    });
    settle(&model, visual);
    land(&model, visual);
    land(&model, visual);
    let (store, at) = sky(&model, visual, |state| {
        (state.galaxy.clone().unwrap(), state.pilot.camera)
    });
    assert_eq!(store.project, STORE);
    let middle = store.land.size.map(|side| side * 0.5);
    assert!((at.at[0] - middle[0]).abs() < 1.0, "{at:?} {middle:?}");
}

#[gpui::test]
fn a_project_whose_sky_cannot_be_read_ends_the_way_to_it(cx: &mut TestAppContext) {
    let _motion = moving(true);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        let backend = DemoBackend::new(Loading::Ready, false).with(Sky::Fails);
        model.observatory_v4.backend = Some(Arc::new(backend));
        model.observatory_v4.demo = None;
        model.workspace.update(cx, |workspace, _| {
            workspace.project_id = Some(STORE.into());
        });
        model.refresh_observatory(cx);
    });
    settle(&model, visual);
    sky(&model, visual, |state| {
        assert!(state.error.is_some());
        assert!(state.travel.is_none() && state.galaxy.is_none());
    });
}

#[gpui::test]
fn the_pictures_of_a_sky_that_left_are_given_back(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    assert_eq!(sky(&model, visual, ObservatoryV4::pictures_kept), 2);
    for count in [80, 120, 160] {
        model.update(visual, |model, cx| {
            model.seed_observatory_demo(count, Loading::Ready, cx);
        });
        settle(&model, visual);
        assert_eq!(sky(&model, visual, ObservatoryV4::pictures_kept), 2);
    }
}

#[gpui::test]
fn the_workspace_offers_the_same_ways_and_goes_to_the_sky(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Consent, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.workspace.update(cx, |workspace, _| {
            workspace.brownfield.state = crate::workspace::BrownfieldOnboardingState::Pending;
        });
        model.select_view(AppView::Workspace, cx);
    });
    settle(&model, visual);
    click(&model, visual, "onboarding:workspace:whole");
    model.read_with(visual, |model, cx| {
        assert_eq!(model.active_view(), AppView::Vault);
        assert_eq!(
            model.workspace.read(cx).brownfield.state,
            crate::workspace::BrownfieldOnboardingState::Enabled
        );
    });
    assert!(matches!(stage(&model, visual), Stage::Sample { .. }));
}

#[gpui::test]
fn a_sky_that_could_not_be_read_says_why_and_tries_again(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Error, 1440.0, 900.0);
    assert!(sky(&model, visual, |state| state.error.is_some()));
    model.update(visual, |model, _| {
        let backend = DemoBackend::new(Loading::Ready, false).with(Sky::Nothing);
        model.observatory_v4.backend = Some(Arc::new(backend));
    });
    click(&model, visual, "observatory-retry");
    assert!(sky(&model, visual, |state| state.error.is_none()
        && state.loaded));
}

#[gpui::test]
fn the_files_of_the_workspace_are_one_step_away_and_back(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Whole, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.select_vault_section(crate::sky::VaultSection::FilesAndGraph, cx);
    });
    settle(&model, visual);
    assert!(there(visual, "observatory-files"));
    assert!(model.read_with(visual, |model, _| model.sees_vault_files()));
    press(&model, visual, "escape");
    assert!(!model.read_with(visual, |model, _| model.sees_vault_files()));
}

/// The files were in front when the project came: the Sky is read when it is asked for.
#[gpui::test]
fn the_sky_is_read_on_the_way_back_from_the_files(cx: &mut TestAppContext) {
    let _motion = moving(false);
    let (model, visual) = open(cx, Shot::Empty, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.select_view(AppView::Logs, cx);
        model.select_vault_section(crate::sky::VaultSection::FilesAndGraph, cx);
        model.workspace.update(cx, |workspace, _| {
            workspace.project_id = Some(STORE.into());
        });
        model.select_view(AppView::Vault, cx);
    });
    settle(&model, visual);
    assert!(!sky(&model, visual, |state| state.loaded));
    click(&model, visual, "observatory-back-to-sky");
    assert!(sky(&model, visual, |state| state.loaded
        && state.galaxy.is_some()));
}
