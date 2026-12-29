#![allow(
    clippy::unwrap_used,
    reason = "Interface tests fail at once when an element is not on screen"
)]
//! The `Pulsations` screen in a window (`4D2`): going in and out, the one clock of the replay,
//! the filters that never touch Git, and what must fit in a small window.

use gpui::{
    AppContext as _, Entity, IntoElement, Modifiers, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, point, px, size,
};

use crate::app_model::{AppModel, AppView};
use crate::motion::MotionTestGuard;
use crate::pulsations_v4::demo::{LIVE, WAITING};
use crate::pulsations_v4::history::{MINUTE, State};
use crate::pulsations_v4::stage::current_moment;
use crate::pulsations_v4::{Level, PanelTab, PulseView, SheetTab};

struct Screen(Entity<AppModel>);

impl Render for Screen {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn open(
    cx: &mut TestAppContext,
    width: f32,
    height: f32,
) -> (Entity<AppModel>, &mut VisualTestContext) {
    let (screen, visual) = cx.add_window_view(|_, cx| {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            model.workspace.update(cx, |workspace, _| {
                workspace.project_id = Some("pulse-project".into());
                workspace.root_path = Some("C:/fixture/ikore".into());
            });
            model.pulsations_v4.fixed_now = Some(afternoon());
            model.seed_pulsations_demo(false, cx);
            model.select_view(AppView::Pulsations, cx);
        });
        Screen(model)
    });
    let model = screen.read_with(visual, |screen, _| screen.0.clone());
    visual.simulate_resize(size(px(width), px(height)));
    rest(&model, visual);
    (model, visual)
}

/// Half past two of today, where the test runs: the week of the demonstration follows the hour, and
/// what is under a point of the screen must not.
fn afternoon() -> crate::pulsations_v4::history::Ms {
    use chrono::TimeZone as _;
    let today = chrono::Local::now().date_naive();
    let time = today.and_hms_opt(14, 30, 0).unwrap();
    let time = chrono::Local.from_local_datetime(&time).earliest();
    time.unwrap().timestamp_millis()
}

/// Nothing is on its way any more, and the screen was drawn after that.
fn rest(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    visual.run_until_parked();
    for _ in 0..2 {
        model.update(visual, |model, cx| {
            if let Some(run) = model.pulsations_v4.settle() {
                model.entered_run(&run, cx);
            }
            cx.notify();
        });
        visual.run_until_parked();
    }
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let bounds = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not on screen"));
    visual.simulate_click(bounds.center(), Modifiers::default());
    visual.run_until_parked();
}

fn go(model: &Entity<AppModel>, visual: &mut VisualTestContext, level: Level) {
    model.update(visual, |model, cx| model.go_in_pulsations(level, cx));
    rest(model, visual);
}

fn level(model: &Entity<AppModel>, visual: &mut VisualTestContext) -> Level {
    model.read_with(visual, |model, _| model.pulsations_v4.level.clone())
}

#[gpui::test]
fn a_click_on_a_pulse_opens_it_and_escape_goes_back_one_level_at_a_time(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    assert!(visual.debug_bounds("pulse-lanes").is_some());
    assert!(visual.debug_bounds("pulse-lane:implementation").is_some());
    assert!(visual.debug_bounds("pulsations-search").is_some());
    assert!(
        visual.debug_bounds("pulse-replay").is_none(),
        "nothing to replay on the lanes"
    );
    // Where the pulse that waits is, by the same layout the screen paints.
    click(visual, "pulsations-hour");
    rest(&model, visual);
    let at = model.read_with(visual, |model, _| {
        let state = &model.pulsations_v4;
        let run = &state.pulses.runs[state.pulses.run_by_id(WAITING).unwrap()];
        let place = state.lanes_layout().pulse_box(run, state.now()).unwrap();
        let origin = state.bounds.get().origin;
        origin + point(px(place.x + place.w * 0.7), px(place.y + place.h - 6.0))
    });
    visual.simulate_mouse_move(at, None, Modifiers::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("pulse-tip").is_some());
    visual.simulate_click(at, Modifiers::default());
    rest(&model, visual);
    let root = model
        .read_with(visual, |model, _| model.pulsations_v4.root_of(WAITING))
        .unwrap();
    assert_eq!(level(&model, visual), Level::Pulse(root.clone()));
    assert!(visual.debug_bounds("pulse-replay").is_some());
    assert!(
        visual.debug_bounds("replay-live").is_some(),
        "it goes on, so it may be live"
    );

    go(&model, visual, Level::Inside(WAITING.into()));
    assert!(visual.debug_bounds("pulse-sheet").is_some());
    click(visual, "pulse-agent:reviewer");
    let panel = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, _| model.pulsations_v4.panel_tab)
    };
    assert_eq!(panel(&model, visual), PanelTab::Agent);
    let escape = |visual: &mut VisualTestContext| {
        model.update_in(visual, |model, window, cx| {
            assert!(model.handle_shell_escape(window, cx));
        });
        rest(&model, visual);
    };
    escape(visual);
    assert_eq!(
        panel(&model, visual),
        PanelTab::Run,
        "the agent closes first"
    );
    escape(visual);
    assert_eq!(level(&model, visual), Level::Pulse(root));
    escape(visual);
    assert_eq!(level(&model, visual), Level::Lanes);
}

#[gpui::test]
fn the_map_the_trace_the_history_and_the_panel_read_one_clock(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    go(&model, visual, Level::Inside(WAITING.into()));
    // A line of the history takes the replay to its moment. Of those that share one, the last
    // is the line the reader is at.
    click(visual, "pulse-moment:3");
    let (moment, story, at) = model.read_with(visual, |model, _| {
        let state = &model.pulsations_v4;
        let story = state.pulses.story(state.inside().unwrap());
        (story[3].at, story, state.replay.at(state.now()))
    });
    assert_eq!(at, moment);
    let last = story.iter().rposition(|told| told.at == moment);
    assert_eq!(current_moment(&story, at), last);
    let shot = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, _| model.pulsations_v4.shot())
    };
    assert_eq!(shot(&model, visual).at, Some(moment), "the drawing");
    let root = model
        .read_with(visual, |model, _| model.pulsations_v4.root_of(WAITING))
        .unwrap();
    go(&model, visual, Level::Pulse(root));
    assert_eq!(shot(&model, visual).at, Some(moment), "the map");
    click(visual, "pulse-view-trace");
    rest(&model, visual);
    let trace = shot(&model, visual);
    assert_eq!(
        (trace.view, trace.at),
        (PulseView::Trace, Some(moment)),
        "the trace"
    );
    assert!(
        visual.debug_bounds("pulse-panel-moment").is_some(),
        "the panel"
    );
    // Every agent of the run is as it was then, and the present is one click away.
    let states = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, _| {
            let state = &model.pulsations_v4;
            let run = &state.pulses.runs[state.pulses.run_by_id(WAITING).unwrap()];
            run.state_at(state.replay.at(state.now()))
        })
    };
    assert_eq!(states(&model, visual), State::Running);
    click(visual, "replay-live");
    assert_eq!(states(&model, visual), State::NeedsYou);
}

#[gpui::test]
fn the_replay_never_starts_a_run(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    go(&model, visual, Level::Inside(LIVE.into()));
    let before = model.read_with(visual, |model, _| {
        (
            model.pulsations_v4.read.clone(),
            model.pulsations_v4.pulses.runs.len(),
        )
    });
    for selector in [
        "replay-play",
        "replay-before",
        "replay-after",
        "replay-fast",
        "replay-play",
    ] {
        click(visual, selector);
    }
    let after = model.read_with(visual, |model, _| {
        (
            model.pulsations_v4.read.clone(),
            model.pulsations_v4.pulses.runs.len(),
        )
    });
    assert_eq!(before, after);
}

#[gpui::test]
fn a_branch_only_dims_the_others_and_leaves_the_checkout_alone(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.sky.reset_for_project(Some("pulse-project".into()));
        model.sky.branch_switcher.inventory = Some(ikore_core::sky_ui::SkyBranchInventoryView {
            current_branch: "main".into(),
            local_branches: vec!["main".into(), "feat/canvas-zoom".into()],
            remote_branches: Vec::new(),
            offers_new_branch: true,
        });
        cx.notify();
    });
    visual.run_until_parked();
    let own = model.read_with(visual, |model, cx| model.active_branch_name(cx));
    assert_eq!(own.as_deref(), Some("main"));
    let lit = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, _| {
            let lit = model.pulsations_v4.lit();
            (lit.iter().filter(|lit| **lit).count(), lit.len())
        })
    };
    let (all, count) = lit(&model, visual);
    assert_eq!(all, count, "it starts with every branch");
    // The list offers each branch with how much ran on it.
    let offered: Vec<String> = model.read_with(visual, |model, cx| {
        let choices = model.choice_options("pulsations-branch", cx);
        choices
            .iter()
            .map(|choice| choice.value.to_string())
            .collect()
    });
    assert_eq!(offered[0], "");
    assert!(offered.contains(&"feat/canvas-zoom".to_owned()));
    model.update(visual, |model, cx| {
        model.set_pulse_branch(Some("feat/canvas-zoom".into()), cx);
    });
    visual.run_until_parked();
    let (some, _) = lit(&model, visual);
    assert!(some > 0 && some < count);
    assert!(visual.debug_bounds("pulsations-banner").is_some());
    model.read_with(visual, |model, cx| {
        assert_eq!(
            model.active_branch_name(cx),
            own,
            "the checkout did not move"
        );
        assert_eq!(model.inspected_branch, None);
        assert!(
            model.sky.branch_switcher.preview.is_none(),
            "and nobody asked it to"
        );
    });
    click(visual, "pulsations-show-all");
    assert_eq!(lit(&model, visual), (count, count));
}

#[gpui::test]
fn what_the_developer_hid_is_still_hidden_after_another_screen(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    // Tall enough for the whole panel: its last section chooses the states.
    let (model, visual) = open(cx, 1440.0, 1500.0);
    click(visual, "pulse-hide:docs-sync");
    click(visual, "pulse-state:failed");
    let shown = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, _| {
            let state = &model.pulsations_v4;
            let lanes = state.shown_lanes();
            let names = lanes
                .iter()
                .map(|lane| state.pulses.lanes[*lane].id.clone());
            (names.collect::<Vec<_>>(), state.filter.states.clone())
        })
    };
    let before = shown(&model, visual);
    assert!(!before.0.contains(&"docs-sync".to_owned()));
    assert_eq!(before.1, [State::Failed]);
    for view in [AppView::Workspace, AppView::Pulsations] {
        model.update(visual, |model, cx| model.select_view(view, cx));
        rest(&model, visual);
    }
    assert_eq!(shown(&model, visual), before);
}

#[gpui::test]
fn the_search_dims_the_rest_and_enter_opens_what_it_found(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    visual.simulate_keystrokes("/");
    visual.run_until_parked();
    visual.simulate_input("quartzo");
    visual.run_until_parked();
    assert!(visual.debug_bounds("pulsations-results").is_some());
    let found = model.read_with(visual, |model, _| model.pulse_results());
    assert!(found.len() > 1);
    assert!(
        found.iter().all(|(_, why)| why.starts_with("Quartzo in ")),
        "{found:?}"
    );
    visual.simulate_keystrokes("enter");
    rest(&model, visual);
    let newest = model.read_with(visual, |model, _| {
        let pulses = &model.pulsations_v4.pulses;
        pulses.runs[pulses.pulses[found[0].0].root].data.id.clone()
    });
    assert_eq!(level(&model, visual), Level::Pulse(newest));
    model.read_with(visual, |model, _| {
        assert!(
            model.pulsations_v4.filter.is_empty(),
            "the search went away with its result"
        );
    });
}

#[gpui::test]
fn the_keys_play_the_replay_and_go_to_the_next_pulse(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    let first = model.read_with(visual, |model, _| {
        let pulses = &model.pulsations_v4.pulses;
        pulses.runs[pulses.pulses[3].root].data.id.clone()
    });
    go(&model, visual, Level::Pulse(first.clone()));
    model.update_in(visual, |model, window, _| model.shell_focus.focus(window));
    visual.simulate_keystrokes("space");
    assert!(model.read_with(visual, |model, _| model.pulsations_v4.replay.playing));
    visual.simulate_keystrokes("space");
    assert!(!model.read_with(visual, |model, _| model.pulsations_v4.replay.playing));
    visual.simulate_keystrokes("right");
    rest(&model, visual);
    let next = model.read_with(visual, |model, _| {
        let pulses = &model.pulsations_v4.pulses;
        pulses.runs[pulses.pulses[4].root].data.id.clone()
    });
    assert_eq!(level(&model, visual), Level::Pulse(next));
    visual.simulate_keystrokes("left");
    rest(&model, visual);
    assert_eq!(level(&model, visual), Level::Pulse(first));
}

#[gpui::test]
fn the_grid_names_the_pattern_and_shows_only_its_branch(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(visual, "pulse-lane:implementation");
    rest(&model, visual);
    assert_eq!(level(&model, visual), Level::Grid("implementation".into()));
    let pattern = model.read_with(visual, |model, _| {
        model
            .pulsations_v4
            .grid_of("implementation")
            .unwrap()
            .pattern
            .unwrap()
    });
    assert_eq!((pattern.name.as_str(), pattern.failed), ("Lince", 3));
    assert_eq!(pattern.branch.as_deref(), Some("feat/canvas-zoom"));
    click(visual, "pulse-grid-branch");
    let only = model.read_with(visual, |model, _| model.pulsations_v4.grid_branch.clone());
    assert_eq!(only.as_deref(), Some("feat/canvas-zoom"));
    click(visual, "pulsations-back");
    rest(&model, visual);
    assert_eq!(level(&model, visual), Level::Lanes);
}

#[gpui::test]
fn approving_in_the_demonstration_makes_the_chain_grow(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    assert!(visual.debug_bounds("pulse-next-step").is_some());
    let runs = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, _| {
            let pulses = &model.pulsations_v4.pulses;
            pulses
                .pulse_of(pulses.run_by_id(WAITING).unwrap())
                .runs
                .len()
        })
    };
    let before = runs(&model, visual);
    click(visual, "pulse-need-first:approve");
    assert_eq!(runs(&model, visual), before + 1);
    let waits = model.read_with(visual, |model, _| {
        let state = &model.pulsations_v4;
        let run = &state.pulses.runs[state.pulses.run_by_id(WAITING).unwrap()];
        crate::pulsations_v4::panel::waiting_words(run, state.now())
    });
    assert_eq!(waits, None, "nothing waits for the developer any more");
}

/// The checkpoint of the demonstration, open in the panel the app decides it with.
fn open_the_review(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    click(visual, "pulse-need-first:open");
    rest(model, visual);
    assert_eq!(level(model, visual), Level::Inside(WAITING.into()));
    assert!(visual.debug_bounds("review-decision-bar").is_some());
    assert!(visual.debug_bounds("brief-decision").is_some());
}

fn waits(model: &Entity<AppModel>, visual: &mut VisualTestContext) -> bool {
    model.read_with(visual, |model, _| {
        let state = &model.pulsations_v4;
        let run = &state.pulses.runs[state.pulses.run_by_id(WAITING).unwrap()];
        crate::pulsations_v4::panel::waiting_words(run, state.now()).is_some()
    })
}

#[gpui::test]
fn the_demonstration_is_decided_in_the_review_of_the_app(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    open_the_review(&model, visual);
    click(visual, "hitl-approve");
    rest(&model, visual);
    assert!(!waits(&model, visual), "the approval lets the pulse go on");
    // The tab stays, with what each agent handed on and nothing left to decide.
    let (tab, checkpoint) = model.read_with(visual, |model, cx| {
        let hitl = &model.pulsations.read(cx).hitl;
        (
            model.pulsations_v4.sheet_tab,
            hitl.expected_checkpoint.clone(),
        )
    });
    assert_eq!(tab, SheetTab::Review);
    assert!(checkpoint.is_none(), "{checkpoint:?}");
}

#[gpui::test]
fn the_demonstration_says_it_has_no_agent_to_send_work_back_to(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    open_the_review(&model, visual);
    let error = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, cx| {
            model.pulsations.read(cx).hitl.error.clone()
        })
    };
    assert_eq!(error(&model, visual), None);
    click(visual, "hitl-revision");
    assert!(error(&model, visual).unwrap().contains("no agent"));
    assert!(waits(&model, visual));
    // Rejecting asks twice, and decides nothing either.
    click(visual, "hitl-reject");
    click(visual, "hitl-reject");
    assert!(error(&model, visual).unwrap().contains("no agent"));
    assert!(waits(&model, visual));
}

#[gpui::test]
fn the_other_tabs_of_the_demonstration_keep_what_the_run_left(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    open_the_review(&model, visual);
    for tab in [
        "pulsation-preparation",
        "pulsation-artifacts",
        "pulsation-overview",
    ] {
        click(visual, tab);
        assert!(visual.debug_bounds("pulsation-section-scroll").is_some());
        assert!(
            visual.debug_bounds("pulsation-heading").is_none(),
            "{tab} has no host to read from"
        );
    }
}

#[gpui::test]
fn a_run_asked_for_on_another_screen_opens_when_the_screen_does(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |model, cx| model.select_view(AppView::Agents, cx));
    visual.run_until_parked();
    model.update(visual, |model, cx| {
        model.arrive_in_pulsations(LIVE, point(px(700.0), px(500.0)));
        model.select_view(AppView::Pulsations, cx);
    });
    visual.run_until_parked();
    model.update(visual, |_, cx| cx.notify());
    rest(&model, visual);
    assert_eq!(level(&model, visual), Level::Pulse(LIVE.into()));
    // A run nobody knows leaves the screen where it was.
    model.update(visual, |model, cx| {
        model.want_run_in_pulsations("gone");
        cx.notify();
    });
    rest(&model, visual);
    assert_eq!(level(&model, visual), Level::Pulse(LIVE.into()));
}

#[gpui::test]
fn everything_fits_in_a_small_window_with_long_names(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    for (width, height) in [(960.0, 640.0), (1280.0, 800.0)] {
        let (model, visual) = open(cx, width, height);
        model.update(visual, |model, cx| {
            let mut history = model.pulsations_v4.read.clone().unwrap();
            for run in &mut history.runs {
                run.title = Some("VeryLongUnbrokenTitle".repeat(30));
                run.branch = Some("feat/a-very-long-name-of-a-branch-that-never-ends".into());
                for agent in &mut run.agents {
                    agent.name = format!("{} with a very long name", agent.name);
                    agent.summary = Some("Said a lot. ".repeat(40));
                }
            }
            model.take_pulse_history(history, cx);
        });
        let root = model.read_with(visual, |model, _| model.pulsations_v4.root_of(WAITING));
        let inside = |visual: &mut VisualTestContext, selectors: &[&'static str]| {
            let stage = visual.debug_bounds("pulsations-stage").unwrap();
            for selector in selectors {
                let bounds = visual
                    .debug_bounds(selector)
                    .unwrap_or_else(|| panic!("{selector} at {width}"));
                assert!(
                    bounds.left() >= stage.left()
                        && bounds.right() <= stage.right() + px(1.0)
                        && bounds.top() >= stage.top()
                        && bounds.bottom() <= stage.bottom() + px(1.0),
                    "{selector} at {width}: {bounds:?} in {stage:?}"
                );
            }
        };
        inside(visual, &["pulse-lanes", "pulsations-time"]);
        go(&model, visual, Level::Pulse(root.unwrap()));
        inside(visual, &["pulse-replay", "replay-time", "pulse-view-trace"]);
        let bar = visual.debug_bounds("replay-track").unwrap();
        assert!(bar.size.width >= px(120.0), "{bar:?}");
        // What a level says never goes over its own buttons, nor out of its bar.
        click(visual, "pulse-view-trace");
        rest(&model, visual);
        inside(visual, &["pulsations-banner", "pulse-before"]);
        let banner = visual.debug_bounds("pulsations-banner").unwrap();
        let before = visual.debug_bounds("pulse-before").unwrap();
        assert!(
            before.right() <= banner.left(),
            "{before:?} over {banner:?}"
        );
        click(visual, "pulse-view-map");
        rest(&model, visual);
        go(&model, visual, Level::Grid("implementation".into()));
        inside(visual, &["pulsations-banner", "pulse-grid-branch"]);
        let banner = visual.debug_bounds("pulsations-banner").unwrap();
        let only = visual.debug_bounds("pulse-grid-branch").unwrap();
        assert!(only.right() <= banner.right(), "{only:?} out of {banner:?}");
        go(&model, visual, Level::Inside(WAITING.into()));
        inside(
            visual,
            &["pulse-sheet", "pulse-replay", "pulsation-section-scroll"],
        );
        for tab in SheetTab::ALL {
            model.update(visual, |model, cx| model.select_sheet_tab(tab, cx));
            visual.run_until_parked();
            let body = visual.debug_bounds("pulsation-section-body").unwrap();
            assert!(body.size.height > px(150.0), "{tab:?} at {width}: {body:?}");
        }
        // The drawing is still seen over the tabs, unless a small window has a review to read.
        let open = |visual: &mut VisualTestContext| {
            model.read_with(visual, |model, _| model.pulsations_v4.open_height())
        };
        let review = open(visual);
        assert!(
            review >= 190.0 || (height < 700.0 && review == 0.0),
            "{review} at {width}"
        );
        go(&model, visual, Level::Inside(LIVE.into()));
        let live = open(visual);
        assert!(live >= 190.0, "{live} at {width}");
    }
}

#[gpui::test]
fn a_project_without_runs_says_so_and_offers_nothing_to_replay(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.take_pulse_history(Default::default(), cx);
    });
    rest(&model, visual);
    assert!(visual.debug_bounds("pulsations-empty").is_some());
    let empty = model.read_with(visual, |model, _| {
        model.pulsations_v4.pulses.runs.is_empty() && !model.pulsations_v4.beats()
    });
    assert!(empty, "nothing beats when nothing runs");
}

#[gpui::test]
fn a_new_reading_of_the_history_moves_nothing(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    go(&model, visual, Level::Inside(WAITING.into()));
    click(visual, "pulse-moment:2");
    let place = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, _| {
            let state = &model.pulsations_v4;
            (
                state.level.clone(),
                state.replay.at(0),
                state.panel_tab,
                state.sheet_tab,
            )
        })
    };
    let before = place(&model, visual);
    model.update(visual, |model, cx| {
        let mut history = model.pulsations_v4.read.clone().unwrap();
        // One more run arrives, before all the others.
        let mut early = history.runs[0].clone();
        early.id = "early".into();
        early.start_ms -= 90 * MINUTE;
        history.runs.insert(0, early);
        model.take_pulse_history(history, cx);
    });
    rest(&model, visual);
    assert_eq!(place(&model, visual), before);
}

/// A camera the developer moved stays where it was left while runs go on (the review of 4D2).
#[gpui::test]
fn a_new_reading_leaves_the_map_where_the_developer_put_it(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    let root = model.read_with(visual, |model, _| model.pulsations_v4.root_of(WAITING));
    go(&model, visual, Level::Pulse(root.unwrap()));
    let camera = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, _| model.pulsations_v4.map_camera)
    };
    let first = camera(&model, visual);
    let stage = visual.debug_bounds("pulsations-stage").unwrap();
    visual.simulate_event(gpui::ScrollWheelEvent {
        position: stage.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(200.0))),
        ..Default::default()
    });
    visual.run_until_parked();
    let moved = camera(&model, visual);
    assert_ne!(moved, first);
    model.update(visual, |model, cx| {
        let mut history = model.pulsations_v4.read.clone().unwrap();
        history.runs[0].title = Some("Another title".into());
        model.take_pulse_history(history, cx);
    });
    visual.run_until_parked();
    assert_eq!(camera(&model, visual), moved);
}

/// What was under the pointer is somewhere else when the time moves: the tip does not stay on it,
/// whether the time flies there or jumps, with reduced motion.
#[gpui::test]
fn the_tip_leaves_when_the_time_moves_under_a_still_pointer(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    for reduced in [false, true] {
        crate::motion::set_app_reduced_motion(reduced);
        click(visual, "pulsations-week");
        rest(&model, visual);
        let (run, at) = model.read_with(visual, |model, _| {
            let state = &model.pulsations_v4;
            let (layout, now) = (state.lanes_layout(), state.now());
            // The first pulse the week shows, days ago: the last hour has nothing there.
            let seen = state.pulses.runs.iter().find_map(|run| {
                let place = layout.pulse_box(run, now)?;
                let at = [place.x + place.w * 0.5, place.y + place.h * 0.7];
                model.pulse_hit(at).map(|hit| (hit, at))
            });
            let (run, [x, y]) = seen.unwrap();
            (run, state.bounds.get().origin + point(px(x), px(y)))
        });
        visual.simulate_mouse_move(at, None, Modifiers::default());
        visual.run_until_parked();
        let hover = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
            model.read_with(visual, |model, _| model.pulsations_v4.hover.clone())
        };
        assert_eq!(hover(&model, visual), Some(run));
        // A key, not the pointer, takes the time to the last hour.
        model.update(visual, |model, cx| {
            model.fly_to_preset(Some(crate::pulsations_v4::timeline::Preset::Hour), cx);
        });
        visual.run_until_parked();
        rest(&model, visual);
        assert_eq!(hover(&model, visual), None, "reduced motion: {reduced}");
    }
}

/// The key that chooses in a list goes up after the list gave the focus back: it must not open
/// it again.
#[gpui::test]
fn choosing_a_branch_with_enter_closes_the_list(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.sky.reset_for_project(Some("pulse-project".into()));
        model.sky.branch_switcher.inventory = Some(ikore_core::sky_ui::SkyBranchInventoryView {
            current_branch: "main".into(),
            local_branches: vec!["main".into()],
            remote_branches: Vec::new(),
            offers_new_branch: true,
        });
        cx.notify();
    });
    visual.run_until_parked();
    let opened = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, _| model.choice_menu.is_some())
    };
    click(visual, "pulsations-branch");
    assert!(opened(&model, visual));
    visual.simulate_keystrokes("down");
    let enter = gpui::Keystroke::parse("enter").unwrap();
    visual.simulate_keystrokes("enter");
    visual.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    visual.run_until_parked();
    assert!(!opened(&model, visual), "the list closed and stays closed");
    model.read_with(visual, |model, _| {
        assert!(model.pulsations_v4.filter.branch.is_some());
    });
}

/// A real project, with no demonstration under it.
fn real(cx: &mut TestAppContext) -> (Entity<AppModel>, &mut VisualTestContext) {
    let (screen, visual) = cx.add_window_view(|_, cx| Screen(cx.new(crate::layout_tests::fixture)));
    let model = screen.read_with(visual, |screen, _| screen.0.clone());
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    (model, visual)
}

/// `Ctrl+Enter` decides a checkpoint only with its review in front, not from the lanes.
#[gpui::test]
fn the_primary_step_decides_only_what_is_in_front(cx: &mut TestAppContext) {
    use ikore_core::persistence_service::{HitlCheckpoint, PulsationStatus};
    let _motion = MotionTestGuard::new();
    let (model, visual) = real(cx);
    model.update(visual, |model, cx| {
        model.pulsations.update(cx, |state, _| {
            state.pulsations[0].status = PulsationStatus::Checkpoint;
            state.hitl_checkpoints = vec![HitlCheckpoint {
                pulsation_id: state.pulsations[0].id.clone(),
                checkpoint_id: "checkpoint".into(),
                state_version: 1,
            }];
            state.detail_section = crate::pulsations::PulsationDetailSection::Review;
        });
        model.select_view(AppView::Pulsations, cx);
    });
    visual.run_until_parked();
    let step = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, cx| crate::flow::next_steps(model, cx)[0].id)
    };
    assert_eq!(level(&model, visual), Level::Lanes);
    assert_eq!(step(&model, visual), "flow-review-now");
    model.update(visual, |model, cx| {
        model.open_active_run_for_test(cx);
        model.select_sheet_tab(SheetTab::Review, cx);
    });
    visual.run_until_parked();
    assert_eq!(step(&model, visual), "flow-hitl-approve");
    model.update(visual, |model, cx| {
        model.select_sheet_tab(SheetTab::History, cx)
    });
    visual.run_until_parked();
    assert_ne!(step(&model, visual), "flow-hitl-approve");
}

/// What the core leaves out stays out, except what is in the queue or was asked for.
#[gpui::test]
fn only_what_the_screen_still_needs_is_added_to_the_history(cx: &mut TestAppContext) {
    use ikore_core::persistence_service::PulsationStatus;
    let _motion = MotionTestGuard::new();
    let (model, visual) = real(cx);
    let old = "2026-01-01T00:00:00Z";
    model.update(visual, |model, cx| {
        model.pulsations.update(cx, |state, _| {
            for (pulsation, status) in state
                .pulsations
                .iter_mut()
                .zip([PulsationStatus::Idle, PulsationStatus::Done])
            {
                pulsation.status = status;
                pulsation.created_at = old.into();
                pulsation.updated_at = old.into();
            }
        });
        model.select_view(AppView::Pulsations, cx);
        model.join_pulses(cx);
        assert!(model.pulsations_v4.pulses.runs.is_empty());
        // One that is asked for opens, however old it is.
        let id = model.pulsations.read(cx).pulsations[1].id.clone();
        model.want_run_in_pulsations(&id);
        cx.notify();
    });
    rest(&model, visual);
    let ended = model.read_with(visual, |model, cx| {
        model.pulsations.read(cx).pulsations[1].id.clone()
    });
    assert_eq!(level(&model, visual), Level::Inside(ended));
}

/// Another project starts with its own history, and the search field stays on the line.
#[gpui::test]
fn another_project_never_shows_what_ran_in_the_last_one(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.pulsations_v4.demo = false;
        model.workspace.update(cx, |workspace, _| {
            workspace.project_id = Some("another".into());
        });
        assert!(!model.pulsations_v4.pulses.runs.is_empty());
        model.own_pulses(cx);
        let state = &model.pulsations_v4;
        assert!(state.pulses.runs.is_empty() && state.read.is_none());
        assert_eq!(state.project_id.as_deref(), Some("another"));
        assert!(state.search.is_some());
    });
}

/// A project where nothing ran says so and offers how to begin.
#[gpui::test]
fn a_project_without_runs_offers_the_tasks(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        model.take_pulse_history(Default::default(), cx);
    });
    rest(&model, visual);
    click(visual, "pulsations-start");
    assert_eq!(
        model.read_with(visual, |model, _| model.active_view()),
        AppView::Forge
    );
}

/// The keys answer after a click on a button of the screen, which keeps the keyboard, and the
/// button does not answer to Space too.
#[gpui::test]
fn the_keys_still_answer_after_a_click_on_a_button(cx: &mut TestAppContext) {
    let _motion = MotionTestGuard::new();
    let (model, visual) = open(cx, 1440.0, 900.0);
    let first = model.read_with(visual, |model, _| {
        let pulses = &model.pulsations_v4.pulses;
        pulses.runs[pulses.pulses[3].root].data.id.clone()
    });
    go(&model, visual, Level::Pulse(first.clone()));
    let playing = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        model.read_with(visual, |model, _| model.pulsations_v4.replay.playing)
    };
    click(visual, "replay-play");
    assert!(playing(&model, visual));
    let space = gpui::Keystroke::parse("space").unwrap();
    visual.simulate_keystrokes("space");
    visual.simulate_event(gpui::KeyUpEvent { keystroke: space });
    visual.run_until_parked();
    assert!(
        !playing(&model, visual),
        "Space stops what the click started"
    );
    click(visual, "replay-play");
    visual.simulate_keystrokes("right");
    rest(&model, visual);
    assert_ne!(level(&model, visual), Level::Pulse(first));
}
