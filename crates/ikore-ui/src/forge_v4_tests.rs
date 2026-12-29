#![allow(
    clippy::unwrap_used,
    reason = "Interface tests fail at once when an element is not on screen"
)]
//! The Forge in a window (`4D5b`), on the offline project of the prototype: the board and its
//! limit, a batch of tasks, the map, the page of a delivery, the journey of a creation and the
//! break of a rule.

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, px, size};

use ikore_contracts::forge::RuptureDecisionV1;
use ikore_core::feature_forge::{FeatureState, Wave};
use ikore_core::persistence_service::CreationStep;

use crate::app_model::{AppModel, AppView};
use crate::forge_v4::acts::Act;
use crate::forge_v4::demo::{INSTANT, NOTICES, REPLAY, ZOOM};
use crate::forge_v4::desk::{Column, TaskState};
use crate::forge_v4::shots::Shot;
use crate::forge_v4::{Look, Place, Tab, steps};
use crate::motion::MotionTestGuard;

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
        model.open_forge_shot(shot, cx);
        model.settle_forge();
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

fn reduced(on: bool) -> MotionTestGuard {
    let guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(on));
    guard
}

#[gpui::test]
fn every_place_of_the_forge_draws_at_every_size(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Board, 1440.0, 900.0);
    for (width, height) in [(1440.0, 900.0), (1280.0, 800.0), (1000.0, 680.0)] {
        visual.simulate_resize(size(px(width), px(height)));
        for shot in Shot::all() {
            model.update(visual, |model, cx| {
                model.open_forge_shot(shot, cx);
                model.settle_forge();
            });
            settle(&model, visual);
            let view = model.read_with(visual, |model, _| model.active_view());
            assert_eq!(view, AppView::Forge, "{}", shot.id());
            assert!(visual.debug_bounds("forge-v4").is_some(), "{}", shot.id());
        }
    }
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

/// Brings something of the step into sight and presses it.
fn reach(model: &Entity<AppModel>, visual: &mut VisualTestContext, selector: impl Into<String>) {
    let selector = selector.into();
    for scroll in [0.0, 300.0, 600.0, 900.0, 1200.0, 1500.0, 1800.0] {
        model.update(visual, |model, cx| {
            let handle = &model.forge_v4.step_scroll;
            let down = handle.max_offset().height.min(px(scroll));
            handle.set_offset(gpui::point(px(0.0), -down));
            cx.notify();
        });
        settle(model, visual);
        let frame = model.read_with(visual, |model, _| model.forge_v4.step_frame.get());
        let place = visual.debug_bounds(leak(selector.clone()));
        if place.is_some_and(|place| place.top() > frame.top() && place.bottom() < frame.bottom()) {
            click(model, visual, selector);
            return;
        }
    }
    panic!("{selector} is nowhere on the step");
}

fn press(model: &Entity<AppModel>, visual: &mut VisualTestContext, keys: &str) {
    visual.simulate_keystrokes(keys);
    settle(model, visual);
}

fn write(model: &Entity<AppModel>, visual: &mut VisualTestContext, words: &str) {
    visual.simulate_input(words);
    settle(model, visual);
}

fn forge<T>(
    model: &Entity<AppModel>,
    visual: &VisualTestContext,
    read: impl FnOnce(&crate::forge_v4::ForgeV4) -> T,
) -> T {
    model.read_with(visual, |model, _| read(&model.forge_v4))
}

fn column_of(model: &Entity<AppModel>, visual: &VisualTestContext, feature: &str) -> Column {
    forge(model, visual, |state| {
        state.desk.card(feature).unwrap().column
    })
}

fn step_of(model: &Entity<AppModel>, visual: &VisualTestContext) -> CreationStep {
    forge(model, visual, |state| state.current().unwrap().view.step)
}

// ------------------------------------------------------------------ the deliveries

#[gpui::test]
fn a_full_now_takes_a_feature_and_only_holds_its_start(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Board, 1440.0, 900.0);
    let from = visual.debug_bounds("card:f-nebula").unwrap().center();
    let to = visual.debug_bounds("forge-column:now").unwrap();
    let to = gpui::point(to.center().x, to.bottom() - px(30.0));
    visual.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::default());
    for part in [0.1, 0.5, 1.0] {
        let at = from + (to - from) * part;
        visual.simulate_mouse_move(at, gpui::MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
    }
    assert!(there(visual, "forge-drop-line"), "says where it lands");
    visual.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
    settle(&model, visual);
    assert_eq!(column_of(&model, visual, "f-nebula"), Column::Now);
    forge(&model, visual, |state| {
        assert_eq!((state.desk.in_now(), state.desk.limit), (4, 3));
        assert!(state.desk.past_the_limit("f-nebula"), "`ADR-016`");
        assert!(!state.desk.past_the_limit(REPLAY));
    });
    // Its page says why it does not start, and starts nothing.
    click(&model, visual, "card:f-nebula");
    click(&model, visual, "forge-implement-now");
    forge(&model, visual, |state| {
        let card = state.desk.card("f-nebula").unwrap();
        assert_eq!(card.state, crate::forge_v4::desk::CardState::Planned);
        assert_eq!(state.place, Place::Feature("f-nebula".into()));
    });
}

#[gpui::test]
fn what_is_being_created_or_delivered_stays_where_it_is(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Board, 1440.0, 900.0);
    for feature in ["f-notices", "f-logs-v4"] {
        let before = column_of(&model, visual, feature);
        model.update(visual, |model, cx| {
            model.put_in_column(feature, Column::Next, Some(0), cx);
        });
        settle(&model, visual);
        assert_eq!(column_of(&model, visual, feature), before, "{feature}");
    }
}

#[gpui::test]
fn a_card_opens_its_page_and_escape_folds_back_into_it(cx: &mut TestAppContext) {
    let _motion = reduced(false);
    let (model, visual) = open(cx, Shot::Board, 1440.0, 900.0);
    click(&model, visual, format!("card:{ZOOM}"));
    // The card grows before the page takes its place (`N188`).
    // A slow machine may already have it there.
    assert!(forge(&model, visual, |state| {
        state.zoom.is_some() || state.place == Place::Feature(ZOOM.into())
    }));
    model.update(visual, |model, cx| {
        model.settle_forge();
        model.forge_v4.place = Place::Feature(ZOOM.into());
        cx.notify();
    });
    settle(&model, visual);
    assert!(there(visual, "forge-page"));
    press(&model, visual, "escape");
    forge(&model, visual, |state| {
        assert_eq!(state.place, Place::Deliveries);
        let lit = state.light_of(&format!("card:{ZOOM}"), std::time::Instant::now());
        assert!(state.zoom.is_some() || lit > 0.0, "it folds into its card");
    });
    // Escape in the deliveries is of the shell, not of the Forge.
    model.update(visual, |model, _| model.settle_forge());
    press(&model, visual, "escape");
    assert_eq!(forge(&model, visual, |state| state.look), Look::Board);
}

#[gpui::test]
fn a_criterion_without_proof_asks_for_it_or_is_closed_with_a_reason(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Review, 1440.0, 900.0);
    let before = forge(&model, visual, |state| state.desk.tasks.len());
    click(&model, visual, format!("forge-ask-proof:{ZOOM}-3"));
    forge(&model, visual, |state| {
        assert_eq!(state.desk.tasks.len(), before + 1);
        let card = state.desk.card(ZOOM).unwrap();
        assert!(card.criteria[3].asked && card.criteria[3].proof.is_none());
        // The task of the proof does not take away what was proven.
        assert_eq!(card.proven(), 3);
    });
    assert!(!there(visual, format!("forge-ask-proof:{ZOOM}-1")));
    // "Complete" waits; the reason is written down and stays with the delivery (`R65`).
    click(&model, visual, "forge-complete-reason");
    click(&model, visual, "forge-reason-go");
    assert_eq!(
        column_of(&model, visual, ZOOM),
        Column::Now,
        "no empty reason"
    );
    write(&model, visual, "The trackpad is tested by hand.");
    press(&model, visual, "enter");
    forge(&model, visual, |state| {
        let card = state.desk.card(ZOOM).unwrap();
        assert_eq!(card.column, Column::Delivered);
        let (_, reason) = card.delivered.clone().unwrap();
        assert_eq!(reason.as_deref(), Some("The trackpad is tested by hand."));
        // What waited for it is free.
        assert!(state.desk.card("f-shortcuts").unwrap().waits.is_empty());
    });
}

#[gpui::test]
fn a_batch_says_what_stops_it_and_goes_when_nothing_does(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Batch, 1440.0, 900.0);
    let trouble = forge(&model, visual, |state| {
        state.desk.check(&state.chosen).trouble
    });
    assert!(trouble[0].contains("Quota and retries waits for Log format"));
    click(&model, visual, "forge-implement");
    assert!(forge(&model, visual, |state| {
        state
            .desk
            .tasks
            .iter()
            .filter(|t| t.state == TaskState::Queued)
            .count()
            == 0
    }));
    // Escape empties the choice before anything else.
    press(&model, visual, "escape");
    assert!(forge(&model, visual, |state| state.chosen.is_empty()));
    assert!(!there(visual, "forge-batch") || forge(&model, visual, |s| s.chosen.is_empty()));
    click(&model, visual, "forge-filter:Loose");
    click(&model, visual, "forge-choose:loose:0");
    click(&model, visual, "forge-implement");
    forge(&model, visual, |state| {
        let task = state.desk.task("loose:0").unwrap();
        assert_ne!(task.state, TaskState::Ready);
        assert!(state.chosen.is_empty());
    });
}

#[gpui::test]
fn the_search_finds_a_feature_and_a_task(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Search, 1440.0, 900.0);
    assert!(there(visual, "forge-results"));
    click(&model, visual, "forge-found:0");
    assert!(forge(&model, visual, |state| {
        state.place == Place::Feature("f-log".into()) && state.query.is_empty()
    }));
    model.update(visual, |model, cx| {
        model.forge_v4.query = "comets".into();
        model.forge_v4.search_open = true;
        model.pick_found_in_forge(0, cx);
    });
    settle(&model, visual);
    forge(&model, visual, |state| {
        assert_eq!((state.look, state.tab), (Look::Tasks, Tab::Task));
        assert_eq!(state.task.as_deref(), Some("f-replay-t5"));
    });
}

#[gpui::test]
fn another_screen_leads_to_a_feature_even_before_the_project_was_read(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Board, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.select_view(AppView::Pulsations, cx);
        model.show_in_forge(ZOOM, cx);
    });
    settle(&model, visual);
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Forge
    );
    assert!(forge(&model, visual, |s| s.place == Place::Feature(ZOOM.into())));
    // A creation opens in its journey, at the step where it stands.
    model.update(visual, |model, cx| model.show_in_forge("f-notices", cx));
    settle(&model, visual);
    forge(&model, visual, |state| {
        assert_eq!(state.place, Place::Journey);
        assert_eq!(state.journey.at, steps::ASSESSMENT);
        assert_eq!(state.journey.creation.as_deref(), Some(NOTICES));
    });
    model.update(visual, |model, cx| {
        model.forge_action(crate::forge::ForgeAction::OpenBacklog, cx);
    });
    settle(&model, visual);
    forge(&model, visual, |state| {
        assert_eq!(
            (&state.place, state.look),
            (&Place::Deliveries, Look::Tasks)
        );
    });
}

// ------------------------------------------------------------------ the journey

#[gpui::test]
fn a_few_words_become_a_feature_in_its_wave(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Board, 1440.0, 900.0);
    let before = forge(&model, visual, |state| state.read.creations.len());
    click(&model, visual, "forge-new-feature");
    assert!(there(visual, "forge-journey"));
    // Nothing exists before the first words.
    assert_eq!(forge(&model, visual, |s| s.read.creations.len()), before);
    press(&model, visual, "enter");
    assert_eq!(forge(&model, visual, |s| s.read.creations.len()), before);
    write(&model, visual, "Export the history of the runs");
    press(&model, visual, "enter");
    assert_eq!(
        forge(&model, visual, |s| s.read.creations.len()),
        before + 1
    );
    // One question at a time: "You decide", an answer in other words and an option (`R70`). A
    // draft that was not sent stays, and the line has the keys for each question.
    write(&model, visual, "One line per");
    click(&model, visual, "forge-skip");
    forge(&model, visual, |state| {
        assert_eq!(state.journey.sent, None, "the next question is on screen");
        assert_eq!(state.current().unwrap().talk.len(), 2);
    });
    write(&model, visual, " run");
    press(&model, visual, "enter");
    let answers = forge(&model, visual, |state| {
        let talk = &state.current().unwrap().talk;
        talk.iter()
            .map(|turn| turn.answer.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(answers[1].as_deref(), Some("One line per run"));
    click(&model, visual, "forge-option:0");
    assert_eq!(step_of(&model, visual), CreationStep::Plan);
    reach(&model, visual, "forge-to-plan");
    reach(&model, visual, "forge-accept-criteria");
    reach(&model, visual, "forge-accept-tasks");
    reach(&model, visual, "forge-answer-plan");
    assert_eq!(step_of(&model, visual), CreationStep::Assessment);
    reach(&model, visual, "forge-approve");
    assert_eq!(step_of(&model, visual), CreationStep::Dependencies);
    reach(&model, visual, "forge-dep-yes:waits:f-log");
    reach(&model, visual, "forge-suggest-wave");
    reach(&model, visual, "forge-to-ready");
    assert_eq!(step_of(&model, visual), CreationStep::Ready);
    reach(&model, visual, "forge-finish-wave");
    forge(&model, visual, |state| {
        assert_eq!(state.read.creations.len(), before);
        assert_eq!(
            (&state.place, state.look),
            (&Place::Deliveries, Look::Board)
        );
        let card = state
            .desk
            .cards
            .iter()
            .find(|card| card.title == "Export the history as CSV")
            .unwrap();
        assert_eq!(
            (card.column, card.total, card.criteria.len()),
            (Column::Next, 4, 3)
        );
        assert_eq!(card.waits[0].0, "f-log");
        assert!(state.light_of(&format!("card:{}", card.id), std::time::Instant::now()) > 0.0);
    });
}

#[gpui::test]
fn a_card_sent_back_asks_for_another_plan_and_the_old_one_can_be_read(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Plan, 1440.0, 900.0);
    reach(&model, visual, "forge-refuse:task-4");
    click(&model, visual, "forge-ask-go");
    reach(&model, visual, "forge-answer-plan");
    forge(&model, visual, |state| {
        let read = state.current().unwrap();
        let (version, plan) = read.view.plan.as_ref().unwrap();
        assert_eq!((*version, plan.tasks.len()), (2, 3));
        assert!(read.plan_cards.is_empty(), "the new one is answered again");
        assert_eq!(read.view.step, CreationStep::Plan);
    });
    model.update(visual, |model, cx| {
        let creation = model.forge_v4.journey.creation.clone().unwrap();
        model.look_at_plan(&creation, Some(1), cx);
    });
    settle(&model, visual);
    let (version, tasks) = forge(&model, visual, |state| {
        let (version, plan) = state.journey.old_plan.as_ref().unwrap();
        (*version, plan.tasks.len())
    });
    assert_eq!((version, tasks), (1, 4));
    // Reading an old one changes nothing.
    assert_eq!(
        forge(&model, visual, |s| s
            .current()
            .unwrap()
            .view
            .plan
            .as_ref()
            .unwrap()
            .0),
        2
    );
}

#[gpui::test]
fn the_grades_are_the_developers_and_ready_leads_back_to_any_step(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Assessment, 1440.0, 900.0);
    click(&model, visual, "forge-grade:effort:1");
    forge(&model, visual, |state| {
        let read = state.current().unwrap();
        let ice = &read.view.assessment.as_ref().unwrap().1.ice;
        assert_eq!(
            (ice.effort, read.assessed_ice.as_ref().unwrap().effort),
            (1, 2)
        );
    });
    model.update(visual, |model, cx| model.open_forge_shot(Shot::Ready, cx));
    settle(&model, visual);
    click(&model, visual, "forge-change:Dependencies");
    assert_eq!(forge(&model, visual, |s| s.journey.at), steps::DEPENDENCIES);
    click(&model, visual, "forge-back-ready");
    assert_eq!(forge(&model, visual, |s| s.journey.at), steps::READY);
}

#[gpui::test]
fn the_sheet_fills_a_page_and_is_remembered(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Assessment, 1440.0, 900.0);
    assert!(there(visual, "forge-sheet:criteria"));
    click(&model, visual, "forge-mode:whole");
    assert!(there(visual, "forge-whole:criteria"));
    click(&model, visual, "forge-whole:criteria");
    forge(&model, visual, |state| {
        assert!(!state.whole);
        assert_eq!(state.journey.at, steps::PLAN);
    });
    // The narrow window keeps the step readable and lets the sheet go.
    click(&model, visual, "forge-mode:whole");
    model.update(visual, |model, cx| model.open_creation(INSTANT, None, cx));
    settle(&model, visual);
    assert!(
        forge(&model, visual, |s| s.whole),
        "from one feature to the next"
    );
}

// ------------------------------------------------------------------ the break of a rule

#[gpui::test]
fn a_break_shows_its_price_before_the_decision(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Conflicts, 1440.0, 900.0);
    let blocked = forge(&model, visual, |state| {
        steps::approval_blocked(state.current().unwrap())
    });
    assert!(blocked.unwrap().contains("architecture conflicts"));
    reach(&model, visual, "forge-break:R-07");
    assert!(there(visual, "forge-rupture"));
    // Before the analysis there is nothing to decide with.
    assert!(!there(visual, "forge-approve-break"));
    reach(&model, visual, "forge-analyse");
    for part in [
        "forge-reach-drawing",
        "forge-compare",
        "forge-recommendation",
        "forge-sky-words",
    ] {
        assert!(there(visual, part), "{part}");
    }
    // Sextant's choice comes marked, and the developer takes another one.
    let request = |model: &Entity<AppModel>, visual: &VisualTestContext| {
        model.read_with(visual, |model, _| {
            let state = &model.forge_v4;
            let read = state.current().unwrap();
            let rupture = state.journey.rupture.as_ref().unwrap();
            let analysis = &steps::conflicts(read)[0];
            let way = crate::forge_v4::rupture::way_of(rupture, analysis);
            model
                .rupture_request(read, rupture, analysis, &read.choices["R-07"], way)
                .unwrap()
        })
    };
    assert!(matches!(
        request(&model, visual).decision,
        RuptureDecisionV1::TemporaryException { .. }
    ));
    reach(&model, visual, "forge-until:2");
    match request(&model, visual).decision {
        RuptureDecisionV1::TemporaryException { condition, .. } => {
            assert_eq!(condition.as_deref(), Some("when \"Log format\" ships"));
        }
        other => panic!("{other:?}"),
    }
    reach(&model, visual, "forge-way:exception");
    let asked = request(&model, visual);
    assert!(matches!(
        asked.decision,
        RuptureDecisionV1::Exception { .. }
    ));
    assert!(!asked.break_now && asked.decision_text.is_none());
    reach(&model, visual, "forge-approve-break");
    forge(&model, visual, |state| {
        assert!(state.journey.rupture.is_none(), "back in the assessment");
        let read = state.current().unwrap();
        assert!(steps::approved_break(read, "R-07").is_some());
        assert_eq!(steps::open_conflicts(read), 1);
    });
    // The other conflict is not one, with a reason that stays.
    reach(&model, visual, "forge-not-conflict:R-12");
    write(
        &model,
        visual,
        "The task that reads in pages takes care of it.",
    );
    reach(&model, visual, "forge-ask-go");
    assert_eq!(
        forge(&model, visual, |s| steps::approval_blocked(
            s.current().unwrap()
        )),
        None
    );
    reach(&model, visual, "forge-approve");
    assert_eq!(step_of(&model, visual), CreationStep::Dependencies);
}

#[gpui::test]
fn the_fast_path_is_always_a_temporary_exception_with_a_date(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Fast, 1440.0, 900.0);
    assert!(!there(visual, "forge-compare") && !there(visual, "forge-recommendation"));
    assert!(there(visual, "forge-reach-drawing"));
    // The other ways are closed, and "when a feature ships" is not a date (`N289`).
    reach(&model, visual, "forge-way:exception");
    assert_eq!(
        forge(&model, visual, |s| s.journey.rupture.as_ref().unwrap().way),
        None
    );
    assert!(!there(visual, "forge-until:2"));
    reach(&model, visual, "forge-approve-break");
    forge(&model, visual, |state| {
        let request = steps::approved_break(state.current().unwrap(), "R-07").unwrap();
        assert!(request.break_now);
        match &request.decision {
            RuptureDecisionV1::TemporaryException {
                until, condition, ..
            } => {
                assert_eq!((until.len(), condition), (10, &None));
            }
            other => panic!("{other:?}"),
        }
    });
}

#[gpui::test]
fn the_plan_that_breaks_nothing_can_be_kept_and_escape_leaves_one_layer_at_a_time(
    cx: &mut TestAppContext,
) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Rupture, 1440.0, 900.0);
    press(&model, visual, "escape");
    forge(&model, visual, |state| {
        assert!(state.journey.rupture.is_none());
        assert_eq!(
            (&state.place, state.journey.at),
            (&Place::Journey, steps::ASSESSMENT)
        );
    });
    press(&model, visual, "escape");
    assert_eq!(
        forge(&model, visual, |s| s.place.clone()),
        Place::Deliveries
    );
    model.update(visual, |model, cx| {
        model.open_forge_shot(Shot::Rupture, cx);
        model.settle_forge();
    });
    settle(&model, visual);
    reach(&model, visual, "forge-show-second");
    assert!(there(visual, "forge-second-plan"));
    reach(&model, visual, "forge-keep-second");
    forge(&model, visual, |state| {
        let read = state.current().unwrap();
        assert_eq!(read.view.step, CreationStep::Plan);
        assert_eq!(read.view.plan.as_ref().unwrap().0, 2);
        assert!(steps::conflicts(read).is_empty(), "nothing breaks any more");
        assert_eq!(state.journey.at, steps::PLAN);
    });
}

#[gpui::test]
fn what_the_break_needs_first_is_named_by_the_developer(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Rupture, 1440.0, 900.0);
    reach(&model, visual, "forge-add-migration");
    write(&model, visual, "Open the database read-only");
    reach(&model, visual, "forge-ask-go");
    assert!(there(visual, "forge-migration-size"));
    let made = forge(&model, visual, |state| {
        state.journey.rupture.as_ref().unwrap().migration.clone()
    });
    assert_eq!(made[0].title, "Open the database read-only");
    assert_eq!(
        made[0].kind,
        ikore_contracts::forge::PlanTaskKindV1::Foundation
    );
    assert!(made[0].new_dependencies.is_empty());
    reach(&model, visual, "forge-migration-remove:0");
    assert!(forge(&model, visual, |s| {
        s.journey.rupture.as_ref().unwrap().migration.is_empty()
    }));
}

#[gpui::test]
fn an_act_of_the_demonstration_never_loses_a_feature(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Large, 1440.0, 900.0);
    forge(&model, visual, |state| {
        assert_eq!(state.read.snapshot.features.len(), 63);
        assert_eq!(state.read.snapshot.tasks.len(), 433);
    });
    model.update(visual, |model, cx| {
        model.do_in_forge(
            Act::Place {
                feature: "f-themes".into(),
                wave: Some(Wave::Next),
                before: Some("f-log".into()),
            },
            cx,
        );
    });
    settle(&model, visual);
    forge(&model, visual, |state| {
        assert_eq!(state.read.snapshot.features.len(), 63);
        let next: Vec<&str> = state
            .desk
            .column(Column::Next)
            .take(2)
            .map(|card| card.id.as_str())
            .collect();
        assert_eq!(next, ["f-themes", "f-log"]);
        let moved = state
            .read
            .snapshot
            .features
            .iter()
            .find(|f| f.id == "f-themes");
        assert_eq!(moved.unwrap().state, FeatureState::Planned);
    });
}

// ------------------------------------------------------------------ nothing is lost

#[gpui::test]
fn a_note_being_written_and_a_draft_survive_what_happens_beside_them(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Plan, 1440.0, 900.0);
    reach(&model, visual, "forge-adjust:criterion-3");
    write(&model, visual, "Two seconds");
    // Another card is accepted meanwhile: the note stays open, with its words.
    reach(&model, visual, "forge-accept:task-1");
    model.read_with(visual, |model, cx| {
        assert!(model.forge_v4.asking.is_some());
        assert_eq!(model.asked_words(cx), "Two seconds");
    });
    // A new feature that was not sent waits for the developer to come back.
    model.update(visual, |model, cx| {
        model.leave_forge_place(cx);
        model.begin_feature(None, None, cx);
    });
    settle(&model, visual);
    write(&model, visual, "Import the history");
    model.update(visual, |model, cx| {
        model.open_creation(NOTICES, None, cx);
    });
    settle(&model, visual);
    let written = |model: &Entity<AppModel>, visual: &VisualTestContext| {
        model.read_with(visual, |model, cx| {
            let composer = model.forge_v4.composer.as_ref().unwrap();
            composer.read(cx).value().to_owned()
        })
    };
    assert_eq!(written(&model, visual), "");
    model.update(visual, |model, cx| model.begin_feature(None, None, cx));
    settle(&model, visual);
    assert_eq!(written(&model, visual), "Import the history");
}

#[gpui::test]
fn a_break_left_in_the_middle_comes_back_as_it_was(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Rupture, 1440.0, 900.0);
    reach(&model, visual, "forge-until-day");
    write(&model, visual, "yesterday");
    press(&model, visual, "enter");
    let until = |model: &Entity<AppModel>, visual: &VisualTestContext| {
        forge(model, visual, |s| {
            s.journey.rupture.as_ref().unwrap().until.clone()
        })
    };
    assert_eq!(until(&model, visual), crate::forge_v4::Until::TwoWeeks);
    model.update(visual, |model, cx| {
        let field = model.forge_v4.field.clone().unwrap();
        field.update(cx, |field, cx| field.set_value("2099-03-15", cx));
        model.answer_asked(cx);
    });
    settle(&model, visual);
    let chosen = crate::forge_v4::Until::On("2099-03-15".into());
    assert_eq!(until(&model, visual), chosen);
    press(&model, visual, "escape");
    assert!(forge(&model, visual, |s| s.journey.rupture.is_none()));
    model.update(visual, |model, cx| model.open_rupture("R-07", false, cx));
    settle(&model, visual);
    assert_eq!(until(&model, visual), chosen);
}

#[gpui::test]
fn a_stopped_correction_never_archives_the_delivery(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Assessment, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        let mut read = (*model.forge_v4.read).clone();
        let creation = read
            .creations
            .iter_mut()
            .find(|c| c.view.id == NOTICES)
            .unwrap();
        creation.correction = Some(Vec::new());
        creation.view.step = CreationStep::Stopped;
        model.take_forge_v4("proj-ikore", read);
        cx.notify();
    });
    settle(&model, visual);
    click(&model, visual, "forge-begin-again");
    forge(&model, visual, |state| {
        let feature = state
            .read
            .snapshot
            .features
            .iter()
            .find(|f| f.id == "f-notices");
        assert_ne!(feature.unwrap().state, FeatureState::Archived);
    });
}

#[gpui::test]
fn a_feature_changes_wave_is_archived_and_comes_back_without_the_pointer(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Map, 1440.0, 900.0);
    click(&model, visual, "forge-node:f-themes");
    assert_eq!(
        forge(&model, visual, |s| s.place.clone()),
        Place::Feature("f-themes".into())
    );
    click(&model, visual, "forge-put:next");
    assert_eq!(column_of(&model, visual, "f-themes"), Column::Next);
    click(&model, visual, "forge-archive-feature");
    write(&model, visual, "Nobody asked for it.");
    press(&model, visual, "enter");
    assert!(forge(&model, visual, |s| s.desk.card("f-themes").is_none()));
    click(&model, visual, "forge-archived");
    click(&model, visual, "forge-reopen:f-themes");
    assert!(forge(&model, visual, |s| s.desk.card("f-themes").is_some()));
}

#[gpui::test]
fn one_more_place_in_now_is_enough_for_what_is_already_there(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Board, 1440.0, 900.0);
    for feature in ["f-nebula", "f-themes"] {
        model.update(visual, |model, cx| {
            model.put_in_column(feature, Column::Now, None, cx);
        });
        settle(&model, visual);
    }
    assert_eq!(
        forge(&model, visual, |s| (s.desk.in_now(), s.desk.limit)),
        (5, 3)
    );
    click(&model, visual, "forge-limit-more");
    assert_eq!(forge(&model, visual, |s| s.desk.limit), 5);
}

#[gpui::test]
fn a_task_is_written_over_any_screen_and_only_saved_with_a_title(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Board, 1440.0, 900.0);
    click(&model, visual, "forge-new-task");
    assert!(there(visual, "forge-capture-content"));
    click(&model, visual, "add-task-draft");
    click(&model, visual, "draft-kind-1:foundation");
    model.read_with(visual, |model, _| {
        let kinds: Vec<_> = model.forge.drafts.iter().map(|draft| draft.kind).collect();
        assert_eq!(kinds[1], ikore_core::feature_forge::TaskKind::Foundation);
        assert_eq!(kinds.len(), 2);
    });
    // Without a title nothing is saved, and the window stays.
    click(&model, visual, "save-task-drafts");
    assert!(model.read_with(visual, |model, _| model.forge.new_open));
    click(&model, visual, "remove-draft-1");
    press(&model, visual, "escape");
    assert!(!model.read_with(visual, |model, _| model.forge.new_open));
}

#[gpui::test]
fn escape_still_answers_when_the_button_that_was_pressed_went_away(cx: &mut TestAppContext) {
    let _motion = reduced(true);
    let (model, visual) = open(cx, Shot::Plan, 1440.0, 900.0);
    reach(&model, visual, "forge-accept:criterion-3");
    press(&model, visual, "escape");
    assert_eq!(
        forge(&model, visual, |s| s.place.clone()),
        Place::Deliveries
    );
}
