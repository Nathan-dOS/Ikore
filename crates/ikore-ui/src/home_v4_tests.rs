#![allow(
    clippy::unwrap_used,
    reason = "Interface tests fail at once when an element is not on screen"
)]
//! The Home in a window (`4D5a`): the queue that answers and moves on, the five cards of the
//! architecture, one project or all of them, the zoom to another screen and back, and the days
//! of the charts, each under its bar.

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use ikore_core::persistence_service::NeedsYouItem;

use crate::app_model::{AppModel, AppView};
use crate::home_v4::{Picked, Tab, line_key, queue_key};
use crate::motion::MotionTestGuard;
use crate::needs_you::demo::{BIG, LOOP, QUESTION, SMALL, architecture_items};
use crate::pulsations_v4::Level;

const STORE: &str = "proj-store";

fn open(
    cx: &mut TestAppContext,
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
        model.seed_home_demo(false, cx);
        model.home_v4.arrived = None;
        model.select_view(AppView::Home, cx);
        model
    });
    visual.simulate_resize(size(px(width), px(height)));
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

fn leak(selector: String) -> &'static str {
    Box::leak(selector.into_boxed_str())
}

fn click(model: &Entity<AppModel>, visual: &mut VisualTestContext, selector: impl Into<String>) {
    let selector = leak(selector.into());
    let place = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not on screen"));
    visual.simulate_click(place.center(), Modifiers::default());
    settle(model, visual);
}

fn press(model: &Entity<AppModel>, visual: &mut VisualTestContext, keys: &str) {
    visual.simulate_keystrokes(keys);
    settle(model, visual);
}

fn opened(model: &Entity<AppModel>, visual: &VisualTestContext) -> Option<String> {
    model.read_with(visual, |model, _| model.home_v4.open.clone())
}

fn queue(model: &Entity<AppModel>, visual: &VisualTestContext) -> Vec<String> {
    model.read_with(visual, |model, _| {
        let queue = model.home_queue();
        queue.iter().map(|item| item.id.clone()).collect()
    })
}

fn view(model: &Entity<AppModel>, visual: &VisualTestContext) -> AppView {
    model.read_with(visual, |model, _| model.active_view())
}

fn reduced(on: bool) -> MotionTestGuard {
    let guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(on));
    guard
}

// ------------------------------------------------------------------ the queue

#[gpui::test]
fn the_first_of_the_queue_is_open_and_a_new_one_never_takes_its_place(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    assert_eq!(opened(&model, visual).as_deref(), Some(BIG));
    assert!(visual.debug_bounds("needs-files").is_some());
    // One that holds more comes first in the list, and the open one stays open (`R71`).
    model.update(visual, |model, cx| {
        let mut items: Vec<NeedsYouItem> = model.needs_you.waiting().cloned().collect();
        let first = NeedsYouItem {
            id: "checkpoint:new".into(),
            ..items[1].clone()
        };
        items.insert(0, first);
        model.take_needs(items, Vec::new(), true, cx);
    });
    settle(&model, visual);
    assert_eq!(queue(&model, visual)[0], "checkpoint:new");
    assert_eq!(opened(&model, visual).as_deref(), Some(BIG));
    assert!(model.read_with(visual, |model, _| {
        model.needs_you.is_fresh("checkpoint:new")
    }));
    let new = visual.debug_bounds("home-need:checkpoint:new").unwrap();
    let open = visual.debug_bounds(leak(queue_key(BIG))).unwrap();
    assert!(new.bottom() <= open.top() && new.size.height < open.size.height);
}

#[gpui::test]
fn an_answered_one_leaves_and_the_next_one_opens(cx: &mut TestAppContext) {
    let _motion = reduced(false);
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, queue_key(SMALL));
    assert_eq!(opened(&model, visual).as_deref(), Some(SMALL));
    let after = {
        let queue = queue(&model, visual);
        let at = queue.iter().position(|id| id == SMALL).unwrap();
        queue[at + 1].clone()
    };
    // The motion ends by itself; what matters is where it goes.
    model.update(visual, |model, _| model.home_v4.turned = None);
    settle(&model, visual);
    visual.update(|window, cx| {
        model.update(cx, |model, cx| {
            let item = model.needs_you.item(SMALL).unwrap();
            let approve = crate::needs_you::words::choices(item).remove(0);
            model.choose_need(SMALL, approve, window, cx);
            // Read at once: what moves is over by itself in half a second.
            let leaving = &model.home_v4.leaving;
            assert_eq!(leaving.len(), 1, "it is seen going away");
            assert!(leaving[0].height > 100.0, "{}", leaving[0].height);
        });
    });
    settle(&model, visual);
    assert!(!queue(&model, visual).contains(&SMALL.to_owned()));
    assert_eq!(opened(&model, visual), Some(after));
    click(&model, visual, "home-resolved");
    assert!(visual.debug_bounds("home-resolved-list").is_some());
    model.read_with(visual, |model, _| {
        let told = model.home_v4.resolved_today();
        assert_eq!(told[0].words, "Approved · ikore · Implementation #42");
        let runs = &model.home_v4.projects[0];
        assert_eq!(runs.now()[1], 0, "its pulse does not wait any more");
    });
}

#[gpui::test]
fn stopping_always_asks_and_no_key_stops_by_mistake(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, queue_key(LOOP));
    click(&model, visual, format!("need-act:{LOOP}:stop"));
    assert!(visual.debug_bounds("needs-confirm").is_some());
    let asking = |visual: &VisualTestContext| {
        model.read_with(visual, |model, _| model.needs_you.asking.is_some())
    };
    let waits = |visual: &VisualTestContext| queue(&model, visual).contains(&LOOP.to_owned());
    // The safe answer has the keyboard (`R73`).
    visual.update(|window, cx| {
        assert!(model.read(cx).needs_you.safe_focus.is_focused(window));
    });
    press(&model, visual, "enter");
    assert!(!asking(visual) && waits(visual));
    click(&model, visual, format!("need-act:{LOOP}:stop"));
    press(&model, visual, "ctrl-enter");
    assert!(!asking(visual) && waits(visual));
    click(&model, visual, format!("need-act:{LOOP}:stop"));
    press(&model, visual, "escape");
    assert!(!asking(visual) && waits(visual));
    assert_eq!(view(&model, visual), AppView::Home);
    // Only the button itself stops it.
    click(&model, visual, format!("need-act:{LOOP}:stop"));
    click(&model, visual, "needs-confirm-yes");
    assert!(!waits(visual));
}

#[gpui::test]
fn the_keyboard_walks_the_queue_and_answers_the_open_one(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    // The key of the queue steps through it here, instead of opening a card over it.
    press(&model, visual, "ctrl-j");
    assert_eq!(opened(&model, visual).as_deref(), Some(QUESTION));
    assert!(model.read_with(visual, |model, _| !model.needs_you.open));
    // `Ctrl+Enter` takes the suggested answer of a question.
    press(&model, visual, "ctrl-enter");
    assert!(!queue(&model, visual).contains(&QUESTION.to_owned()));
    // The digits and the arrows are those of the card.
    press(&model, visual, "ctrl-j");
    let before = opened(&model, visual);
    press(&model, visual, "down");
    assert_ne!(opened(&model, visual), before);
    press(&model, visual, "up");
    assert_eq!(opened(&model, visual), before);
}

/// The next thing was not read yet when a held key repeats.
#[gpui::test]
fn a_primary_key_held_down_answers_one_thing_only(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, queue_key(SMALL));
    let before = queue(&model, visual);
    for _ in 0..4 {
        press(&model, visual, "ctrl-enter");
    }
    let after = queue(&model, visual);
    assert_eq!(after.len(), before.len() - 1);
    assert_eq!(view(&model, visual), AppView::Home);
    // The key went up, and down again: now it is about the one that is open.
    visual.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("ctrl-enter").unwrap(),
    });
    let next = opened(&model, visual).unwrap();
    press(&model, visual, "ctrl-enter");
    model.read_with(visual, |model, _| {
        let answered = !model.needs_you.waiting().any(|item| item.id == next);
        let asks = model.needs_you.asking.is_some() || model.needs_you.draft.is_some();
        assert!(answered || asks || model.checkpoint_review.is_some());
    });
}

/// What was open left by itself: the key does not answer the one that takes its place.
#[gpui::test]
fn the_primary_key_never_answers_what_was_not_on_screen(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    visual.update(|window, cx| {
        model.update(cx, |model, cx| {
            let left: Vec<NeedsYouItem> = model.needs_you.waiting().skip(1).cloned().collect();
            let many = left.len();
            model.needs_you.seed(left);
            model.home_primary(window, cx);
            assert_eq!(model.needs_you.count(), many);
            assert!(model.checkpoint_review.is_none() && model.home_v4.trip.is_none());
        });
    });
}

#[gpui::test]
fn the_keyboard_comes_back_to_the_queue_after_a_written_answer(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, format!("need-act:{BIG}:adjust"));
    assert!(model.read_with(visual, |model, _| model.needs_you.draft.is_some()));
    visual.simulate_input("Keep the old name");
    press(&model, visual, "enter");
    let first = opened(&model, visual).unwrap();
    assert_ne!(first, BIG);
    press(&model, visual, "down");
    assert_ne!(opened(&model, visual).unwrap(), first);
}

#[gpui::test]
fn another_project_takes_away_what_an_answer_asked_for(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, format!("need-act:{BIG}:adjust"));
    model.update(visual, |model, cx| {
        model.filter_home(Some("proj-docs".into()), cx);
        assert!(model.needs_you.draft.is_none() && model.needs_you.asking.is_none());
    });
}

/// With a review over the Home the queue under it stays put.
#[gpui::test]
fn the_queue_under_a_review_does_not_move(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, format!("need-act:{BIG}:review"));
    assert!(!model.read_with(visual, |model, _| model.home_has_the_queue()));
}

#[gpui::test]
fn the_counter_of_the_header_goes_to_the_queue(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1280.0, 800.0);
    model.update(visual, |model, _| {
        let end = model.home_v4.scroll.max_offset().height;
        model.home_v4.scroll.set_offset(gpui::point(px(0.0), -end));
    });
    settle(&model, visual);
    click(&model, visual, "header-needs-you");
    model.read_with(visual, |model, _| {
        assert!(!model.needs_you.open, "no card over the queue itself");
        assert_eq!(model.home_v4.scroll.offset().y, px(0.0));
    });
}

/// The decision seen in the code, the exception made by hand, the one that ended, the analysis
/// left for later and the plan to review (`I97`).
#[gpui::test]
fn the_five_cards_of_the_architecture_are_answered_on_the_home(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.needs_you.seed(architecture_items());
        model.derive_home();
        cx.notify();
    });
    settle(&model, visual);
    for (id, answer) in [
        ("observed:demo", "exceptions"),
        ("architecture:manual", "accept"),
        ("architecture:expired", "extend"),
        ("feature:analysis", "leave"),
        ("feature:plan", "leave"),
    ] {
        click(&model, visual, queue_key(id));
        assert_eq!(opened(&model, visual).as_deref(), Some(id));
        click(&model, visual, format!("need-act:{id}:{answer}"));
        assert!(!queue(&model, visual).contains(&id.to_owned()), "{id}");
    }
    model.read_with(visual, |model, _| {
        assert_eq!(model.home_v4.resolved_today().len(), 5);
        assert_eq!(model.needs_you.count(), 0);
    });
    assert!(visual.debug_bounds("home-calm").is_some());
}

#[gpui::test]
fn what_was_written_survives_another_screen(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, format!("need-act:{BIG}:adjust"));
    visual.simulate_input("Read the hours from the settings");
    settle(&model, visual);
    model.update(visual, |model, cx| model.select_view(AppView::Vault, cx));
    settle(&model, visual);
    model.update(visual, |model, cx| {
        assert!(model.needs_you.draft.is_none());
        model.select_view(AppView::Home, cx);
    });
    settle(&model, visual);
    click(&model, visual, format!("need-act:{BIG}:adjust"));
    model.read_with(visual, |model, cx| {
        let draft = model.needs_you.draft.as_ref().unwrap();
        assert_eq!(
            draft.input.read(cx).value(),
            "Read the hours from the settings"
        );
    });
}

// ------------------------------------------------------------------ one project, or all

#[gpui::test]
fn one_project_is_chosen_and_escape_shows_them_all_again(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 1500.0);
    let all = queue(&model, visual).len();
    click(&model, visual, format!("home-project:{STORE}"));
    model.read_with(visual, |model, cx| {
        assert_eq!(model.home_v4.filter.as_deref(), Some(STORE));
        assert!(
            model
                .home_queue()
                .iter()
                .all(|item| item.project_id == STORE)
        );
        assert!(
            model
                .home_v4
                .lines
                .iter()
                .all(|line| line.project.as_ref().is_some_and(|(id, _)| id == STORE))
        );
        assert_eq!(model.open_project_id(cx).as_deref(), Some("proj-ikore"));
    });
    // The keys stay inside the project.
    for _ in 0..4 {
        press(&model, visual, "ctrl-j");
        let open = opened(&model, visual).unwrap();
        assert!(queue(&model, visual).contains(&open));
    }
    press(&model, visual, "escape");
    model.read_with(visual, |model, _| assert_eq!(model.home_v4.filter, None));
    assert_eq!(queue(&model, visual).len(), all);
    // The first item of the top line does the same, and there is no menu of branches (`R78`).
    assert!(visual.debug_bounds("home-filter").is_some());
    assert!(visual.debug_bounds("topline-branch").is_none());
}

#[gpui::test]
fn the_search_goes_to_a_project_a_wait_or_a_run(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    let find = |visual: &mut VisualTestContext, words: &str| {
        click(&model, visual, "home-search");
        visual.simulate_input(words);
        settle(&model, visual);
        assert!(visual.debug_bounds("home-results").is_some());
        press(&model, visual, "enter");
    };
    find(visual, "loja");
    model.read_with(visual, |model, _| {
        assert_eq!(model.home_v4.filter.as_deref(), Some(STORE));
        assert!(!model.home_v4.search_open && model.home_v4.query.is_empty());
    });
    // What waits in another project opens there, with every project again.
    find(visual, "Orvalho");
    assert_eq!(opened(&model, visual).as_deref(), Some(LOOP));
    find(visual, "nightly");
    model.read_with(visual, |model, _| {
        assert_eq!(
            model.home_v4.picked,
            Some(Picked::Run {
                project: STORE.into(),
                run: "exec-store-5".into()
            })
        );
    });
}

// ------------------------------------------------------------------ to another screen, and back

#[gpui::test]
fn a_run_opens_by_a_zoom_and_escape_folds_it_into_the_same_place(cx: &mut TestAppContext) {
    let _motion = reduced(false);
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |model, _| {
        model
            .home_v4
            .scroll
            .set_offset(gpui::point(px(0.0), px(-120.0)));
    });
    settle(&model, visual);
    click(&model, visual, queue_key(SMALL));
    model.update(visual, |model, _| model.home_v4.turned = None);
    settle(&model, visual);
    let scrolled = model.read_with(visual, |model, _| model.home_v4.scroll.offset());
    click(&model, visual, "home-see-pulsations");
    assert!(visual.debug_bounds("home-trip").is_some(), "it grows");
    assert_eq!(view(&model, visual), AppView::Home, "before it lands");
    visual.executor().advance_clock(crate::motion::HOME_ZOOM_IN);
    settle(&model, visual);
    assert_eq!(view(&model, visual), AppView::Pulsations);
    model.update(visual, |model, _| {
        assert!(model.shell_motion.entered_from_home);
        model.pulsations_v4.settle();
        let run = crate::pulsations_v4::demo::WAITING.to_owned();
        assert_eq!(model.pulsations_v4.level, Level::Inside(run));
    });
    settle(&model, visual);
    assert!(visual.debug_bounds("topline-back-home").is_some());
    // One step back is the Home, and not the pulse around the run (`4.6.6`).
    press(&model, visual, "escape");
    assert_eq!(view(&model, visual), AppView::Home);
    model.read_with(visual, |model, _| {
        assert_eq!(model.home_v4.scroll.offset(), scrolled);
        // The way back was taken: a second `Esc` does not take it again.
        assert!(model.home_v4.came.is_none() && !model.shell_motion.entered_from_home);
    });
    assert_eq!(opened(&model, visual).as_deref(), Some(SMALL));
}

#[gpui::test]
fn deeper_than_where_the_home_led_escape_goes_out_one_level_first(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, queue_key(SMALL));
    click(&model, visual, "home-see-pulsations");
    model.update(visual, |model, cx| {
        model.pulsations_v4.settle();
        model.go_in_pulsations(Level::Grid("implementation".into()), cx);
        model.pulsations_v4.settle();
    });
    press(&model, visual, "escape");
    assert_eq!(view(&model, visual), AppView::Pulsations);
    model.update(visual, |model, _| {
        model.pulsations_v4.settle();
    });
    press(&model, visual, "escape");
    assert_eq!(view(&model, visual), AppView::Home);
}

#[gpui::test]
fn a_run_of_another_project_opens_that_project(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, "home-see-pulsations");
    model.update(visual, |model, cx| {
        model.pulsations_v4.settle();
        assert_eq!(model.active_view(), AppView::Pulsations);
        assert_eq!(model.open_project_id(cx).as_deref(), Some(STORE));
        assert_eq!(
            model.pulsations_v4.level,
            Level::Inside("exec-store-12".into())
        );
        assert!(model.visit.is_none(), "there is one way back, not two");
    });
}

#[gpui::test]
fn the_review_opens_over_the_home_and_folds_back_into_the_queue(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, format!("need-act:{BIG}:review"));
    assert!(model.read_with(visual, |model, _| model.checkpoint_review.is_some()));
    press(&model, visual, "escape");
    model.read_with(visual, |model, _| {
        assert!(model.checkpoint_review.is_none());
        assert_eq!(model.active_view(), AppView::Home);
        assert_eq!(model.home_v4.flash.as_ref().unwrap().0, queue_key(BIG));
    });
}

#[gpui::test]
fn a_line_leads_to_its_screen_and_is_dimmed_after(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 1500.0);
    let id = model.read_with(visual, |model, _| {
        let line = model
            .home_v4
            .lines
            .iter()
            .find(|line| line.words.contains("Refund"));
        line.unwrap().id.clone()
    });
    click(&model, visual, line_key(&id));
    model.read_with(visual, |model, _| {
        assert_eq!(model.home_v4.picked, Some(Picked::Line(id.clone())));
        assert_eq!(model.active_view(), AppView::Home, "a click only shows it");
    });
    click(&model, visual, format!("home-go:{id}"));
    assert_eq!(view(&model, visual), AppView::Pulsations);
    press(&model, visual, "escape");
    model.read_with(visual, |model, _| {
        assert_eq!(model.active_view(), AppView::Home);
        let line = model.home_v4.lines.iter().find(|line| line.id == id);
        assert!(model.home_v4.has_seen(line.unwrap()));
    });
}

#[gpui::test]
fn with_nothing_waiting_it_says_what_comes_next(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.needs_you.seed(Vec::new());
        model.derive_home();
        cx.notify();
    });
    settle(&model, visual);
    assert!(visual.debug_bounds("home-calm").is_some());
    assert!(visual.debug_bounds("home-next-step").is_some());
    let next = model.read_with(visual, |model, _| model.home_expected());
    assert!(next.unwrap().label.starts_with("Implementation"));
    // On from where the developer was (`UF8`).
    model.update(visual, |model, cx| model.select_view(AppView::Notes, cx));
    settle(&model, visual);
    model.update(visual, |model, cx| model.select_view(AppView::Home, cx));
    settle(&model, visual);
    click(&model, visual, "home-step:resume");
    assert_eq!(view(&model, visual), AppView::Notes);
}

/// A project that does not open leaves the Home as it was, and nothing jumps later.
#[gpui::test]
fn a_trip_that_cannot_go_on_is_given_up(cx: &mut TestAppContext) {
    let _motion = reduced(false);
    let (model, visual) = open(cx, 1440.0, 900.0);
    let go = || crate::home_v4::trip::Go::Lanes(Some(STORE.into()));
    let start = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            model.update(cx, |model, cx| {
                model.go_from_home(go(), "home-strip:proj-store", window, cx);
                assert!(model.home_v4.trip.is_some());
            });
        });
    };
    // Another way was taken while the thing grew: the newest one counts.
    start(&model, visual);
    model.update(visual, |model, cx| model.select_view(AppView::Forge, cx));
    visual
        .executor()
        .advance_clock(crate::motion::HOME_ZOOM_IN * 2);
    settle(&model, visual);
    model.read_with(visual, |model, _| {
        assert_eq!(model.active_view(), AppView::Forge);
        assert!(model.home_v4.trip.is_none() && model.home_v4.came.is_none());
    });
    // `Esc` does not wait for a project that takes long to open.
    model.update(visual, |model, cx| model.select_view(AppView::Home, cx));
    start(&model, visual);
    model.update(visual, |model, cx| {
        model.home_v4.pending = Some((STORE.into(), go()));
        assert!(model.home_escape(cx));
        assert!(model.home_v4.pending.is_none() && model.home_v4.trip.is_none());
        // Opened by hand later, the project opens as always.
        model.home_project_opened(STORE, cx);
        assert_eq!(model.active_view(), AppView::Home);
    });
}

// ------------------------------------------------------------------ the week and the panel

/// `N235`: in the prototype the names of the days came together. Each one is centred under its
/// bar here, and none touches the next.
#[gpui::test]
fn each_day_of_the_charts_has_its_name_centred_under_its_bar(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 2200.0);
    click(&model, visual, "home-number:tokens");
    model.read_with(visual, |model, _| assert_eq!(model.home_v4.tab, Tab::Week));
    for (chart, mark) in [
        ("home-tokens", "bar"),
        ("home-runs", "bar"),
        ("home-typical", "point"),
        ("home-rework", "point"),
    ] {
        let mut before = None;
        for day in 0..7 {
            let name = visual
                .debug_bounds(leak(format!("{chart}-day:{day}")))
                .unwrap();
            let bar = visual
                .debug_bounds(leak(format!("{chart}-{mark}:{day}")))
                .unwrap();
            let apart = f32::from(name.center().x - bar.center().x).abs();
            assert!(apart <= 1.0, "{chart} day {day} is {apart} px from its bar");
            assert!(name.top() >= bar.bottom());
            if let Some(before) = before.replace(name.right()) {
                assert!(name.left() - before >= px(4.0), "{chart} day {day}");
            }
        }
    }
}

#[gpui::test]
fn the_panel_has_the_item_the_week_and_the_system_and_nothing_of_the_learning(
    cx: &mut TestAppContext,
) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    for (tab, selector) in [
        (Tab::Week, "home-tab:week"),
        (Tab::System, "home-tab:system"),
        (Tab::Item, "home-tab:item"),
    ] {
        click(&model, visual, selector);
        assert_eq!(model.read_with(visual, |model, _| model.home_v4.tab), tab);
    }
    assert!(visual.debug_bounds("home-tab:learning").is_none(), "N237");
    // The button that hides it is on the panel, and the one that shows it on the top line.
    click(&model, visual, "context-rail-toggle");
    click(&model, visual, "topline-show-panel");
    assert!(!model.read_with(visual, |model, cx| model.context_rail_collapsed(cx)));
}

/// What is out of sight is not worked out on every frame, and the page is as long as it was.
#[gpui::test]
fn a_band_under_the_fold_only_keeps_its_place(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 700.0);
    let read = |visual: &VisualTestContext| {
        model.read_with(visual, |model, _| {
            let state = &model.home_v4;
            let offset = state.scroll.offset().y;
            let far = |place: usize| state.bands[place].get().is_far(state.bounds.get(), offset);
            (far(3), state.scroll.max_offset().height)
        })
    };
    let (far, length) = read(visual);
    assert!(far && length > px(400.0));
    model.update(visual, |model, _| {
        let end = gpui::point(px(0.0), -length);
        model.home_v4.scroll.set_offset(end);
    });
    settle(&model, visual);
    assert_eq!(read(visual), (false, length));
}

#[gpui::test]
fn everything_stays_inside_its_band_at_every_width(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, 1440.0, 900.0);
    for (width, height) in [(1440.0, 900.0), (1280.0, 800.0), (960.0, 640.0)] {
        visual.simulate_resize(size(px(width), px(height)));
        settle(&model, visual);
        let page = visual.debug_bounds("home").unwrap();
        let inside = |visual: &mut VisualTestContext, selector: &'static str| {
            let band = visual.debug_bounds(selector).unwrap();
            assert!(
                band.left() >= page.left() && band.right() <= page.right(),
                "{selector} at {width}: {band:?} in {page:?}"
            );
        };
        inside(visual, "home-queue");
        inside(visual, "home-pulses");
        // The others are under the fold: they are drawn as the page comes to them.
        model.update(visual, |model, _| {
            let scroll = &model.home_v4.scroll;
            scroll.set_offset(gpui::point(px(0.0), -scroll.max_offset().height));
        });
        settle(&model, visual);
        inside(visual, "home-since");
        inside(visual, "home-week");
        let week = visual.debug_bounds("home-week").unwrap();
        assert!(week.top() >= page.top() && week.bottom() <= page.bottom());
        for number in ["tokens", "runs", "failures", "typical", "rework"] {
            let cell = visual
                .debug_bounds(leak(format!("home-number:{number}")))
                .unwrap();
            assert!(cell.right() <= page.right(), "{number} at {width}");
        }
        let strip = visual.debug_bounds("home-strip:proj-store").unwrap();
        assert!(strip.size.width > px(200.0), "{strip:?} at {width}");
        model.update(visual, |model, _| {
            model.home_v4.scroll.set_offset(gpui::Point::default());
        });
    }
}

/// "yesterday 22:50" did not fit beside the words, and the hours of today began elsewhere.
#[test]
fn a_run_that_began_yesterday_says_each_day_once() {
    let told = |days: &[&str]| {
        crate::home_v4::panel::days_told(days.iter().map(|day| (*day).to_owned()))
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect::<Vec<_>>()
    };
    assert_eq!(told(&["today", "today"]), ["", ""]);
    assert_eq!(
        told(&["yesterday", "yesterday", "today", "today"]),
        ["yesterday", "", "today", ""]
    );
}
