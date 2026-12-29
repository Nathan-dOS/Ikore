#![allow(
    clippy::unwrap_used,
    reason = "Interface tests fail at once when an element is not on screen"
)]
//! The Logs in a window (`4D3`), on the demonstration week of the prototype: the explorer and
//! its patterns, a run and the others of its agent, what comes open by itself, the live run that
//! stops following when the developer scrolls, the recorded terminal, the arrivals from the
//! other screens and the sizes of the window.

use gpui::{
    Entity, Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, point, px,
    size,
};

use ikore_core::host::timeline::TimelineEventKind;
use ikore_core::llm::LlmExecutionSnapshot;
use ikore_core::persistence_service::{
    LogEvent, LogFrame, LogRun, LogRunDetail, LogRunStatus, LogsReading,
};

use crate::app_model::{AppModel, AppView};
use crate::logs::{LogsBackend, LogsFuture, LogsSnapshot};
use crate::logs_v4::data::{Level, Scope};
use crate::logs_v4::demo::{FAILED, LIVE};
use crate::logs_v4::shots::Shot;
use crate::logs_v4::{LogsV4, Mode, PanelTab, Surface, Wanted};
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
        model.open_logs_shot(shot, cx);
        model.settle_logs();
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

fn reduced() -> MotionTestGuard {
    let guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(true));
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

fn wheel(model: &Entity<AppModel>, visual: &mut VisualTestContext, over: &str, down: f32) {
    let place = visual
        .debug_bounds(leak(over.to_owned()))
        .unwrap_or_else(|| panic!("{over} is not on screen"));
    visual.simulate_event(ScrollWheelEvent {
        position: point(place.center().x, place.bottom() - px(120.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-down))),
        ..Default::default()
    });
    settle(model, visual);
}

fn logs<T>(
    model: &Entity<AppModel>,
    visual: &VisualTestContext,
    read: impl FnOnce(&LogsV4) -> T,
) -> T {
    model.read_with(visual, |model, _| read(&model.logs_v4))
}

fn opened(model: &Entity<AppModel>, visual: &VisualTestContext) -> Option<String> {
    logs(model, visual, |state| state.open.clone())
}

/// The place of the run on screen in the history of its agent.
fn agent_of(model: &Entity<AppModel>, visual: &VisualTestContext) -> (String, u32) {
    logs(model, visual, |state| {
        let run = state.run().unwrap();
        (run.data.agent_id.clone(), run.attempt)
    })
}

#[gpui::test]
fn every_place_of_the_logs_draws_at_every_size(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Explorer, 1440.0, 900.0);
    for (width, height) in [(1440.0, 900.0), (1280.0, 800.0), (1000.0, 680.0)] {
        visual.simulate_resize(size(px(width), px(height)));
        for shot in Shot::all() {
            model.update(visual, |model, cx| {
                model.open_logs_shot(shot, cx);
                model.settle_logs();
            });
            settle(&model, visual);
            let view = model.read_with(visual, |model, _| model.active_view());
            assert_eq!(view, AppView::Logs, "{}", shot.id());
            assert!(
                visual.debug_bounds("logs-screen").is_some(),
                "{}",
                shot.id()
            );
            let run = opened(&model, visual).is_some();
            let place = if run { "logs-run" } else { "logs-explorer" };
            assert!(there(visual, place), "{} draws {place}", shot.id());
        }
    }
}

#[gpui::test]
fn a_pattern_opens_on_its_occurrences_and_one_of_them_on_its_run(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Explorer, 1440.0, 900.0);
    assert_eq!(logs(&model, visual, |state| state.mode), Mode::Patterns);
    click(&model, visual, "logs-pattern:0");
    let pattern = logs(&model, visual, |state| state.open_pattern.clone());
    assert!(pattern.is_some(), "the pattern opened");
    let row = (1..8)
        .find(|index| there(visual, format!("logs-occurrence:{index}")))
        .unwrap();
    click(&model, visual, format!("logs-occurrence:{row}"));
    assert!(opened(&model, visual).is_some());
    assert_eq!(
        logs(&model, visual, |state| state.panel_tab),
        PanelTab::Block,
        "the step of the occurrence is in the panel"
    );
    assert!(
        logs(&model, visual, |state| state.cursor.is_none()),
        "a step chosen is not a replay"
    );
    press(&model, visual, "escape");
    assert!(opened(&model, visual).is_none());
    assert!(there(visual, "logs-explorer"));
    assert_eq!(
        logs(&model, visual, |state| state.open_pattern.clone()),
        pattern,
        "the explorer is as it was left"
    );
}

#[gpui::test]
fn the_facets_of_the_panel_become_chips_and_the_scope_widens(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Explorer, 1440.0, 900.0);
    let problems = logs(&model, visual, |state| state.explorer.events.len());
    click(&model, visual, "logs-scope-all");
    let everything = logs(&model, visual, |state| state.explorer.events.len());
    assert!(everything > problems, "{everything} > {problems}");
    assert_eq!(
        logs(&model, visual, |state| state.filters.scope),
        Scope::Everything
    );
    click(&model, visual, "logs-mode-events");
    assert!((0..6).any(|index| there(visual, format!("logs-event:{index}"))));

    model.update(visual, |model, cx| {
        model.toggle_log_facet(crate::logs_v4::data::Facet::Kind, Level::Error.words(), cx);
    });
    settle(&model, visual);
    let errors = logs(&model, visual, |state| state.explorer.events.len());
    assert!(errors > 0 && errors < everything);
    click(&model, visual, "logs-chip:0");
    assert_eq!(
        logs(&model, visual, |state| state.explorer.events.len()),
        everything
    );
}

#[gpui::test]
fn the_search_of_the_top_line_takes_words_after_a_slash(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Explorer, 1440.0, 900.0);
    press(&model, visual, "/");
    visual.simulate_input("cargo");
    settle(&model, visual);
    assert_eq!(
        logs(&model, visual, |state| state.filters.query.clone()),
        "cargo"
    );
    let found = logs(&model, visual, |state| state.explorer.events.len());
    assert!(found > 0);
}

#[gpui::test]
fn a_run_walks_to_the_others_of_its_agent(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    let (agent, attempt) = agent_of(&model, visual);
    assert!(attempt > 0);
    let start = opened(&model, visual).unwrap();
    click(&model, visual, "logs-run-previous");
    let previous = opened(&model, visual).unwrap();
    assert_ne!(previous, start);
    assert_eq!(agent_of(&model, visual), (agent.clone(), attempt - 1));
    // And the keys do the same.
    press(&model, visual, "alt-right");
    assert_eq!(opened(&model, visual).unwrap(), start);
    // The strip holds the last runs of the same agent.
    let strip = (0..15)
        .filter(|index| there(visual, format!("logs-strip-run:{index}")))
        .count();
    assert!(strip > 1 && strip <= 15, "{strip}");
}

#[gpui::test]
fn only_what_went_wrong_or_still_waits_comes_open(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    logs(&model, visual, |state| {
        let run = state.run().unwrap();
        assert!(run.blocks.iter().any(|block| block.level == Level::Error));
        for block in &run.blocks {
            if !block.has_body() || state.toggles.contains_key(&block.key) {
                continue;
            }
            let wrong = matches!(block.level, Level::Error | Level::Refused)
                || (matches!(block.level, Level::Quota | Level::Wait) && block.meta == "waiting");
            assert_eq!(
                state.is_open(block),
                wrong,
                "{} · {:?}",
                block.title,
                block.level
            );
        }
    });
}

#[gpui::test]
fn scrolling_a_live_run_stops_following_it_until_jump_to_now(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Live, 1000.0, 680.0);
    assert_eq!(opened(&model, visual).as_deref(), Some(LIVE));
    assert!(logs(&model, visual, |state| state.follow));
    assert!(!there(visual, "logs-jump"));
    wheel(&model, visual, "logs-run", -900.0);
    assert!(
        !logs(&model, visual, |state| state.follow),
        "scrolling up pauses"
    );
    click(&model, visual, "logs-jump");
    assert!(logs(&model, visual, |state| state.follow));
}

#[gpui::test]
fn the_wheel_scrolls_the_blocks_of_a_run(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1000.0, 680.0);
    model.update(visual, |model, cx| {
        model.logs_v4.blocks_list.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.0),
        });
        cx.notify();
    });
    settle(&model, visual);
    let top = |state: &LogsV4| {
        let at = state.blocks_list.logical_scroll_top();
        (at.item_ix, f32::from(at.offset_in_item))
    };
    let before = logs(&model, visual, top);
    wheel(&model, visual, "logs-run", 240.0);
    let after = logs(&model, visual, top);
    assert!(after > before, "{before:?} → {after:?}");
}

#[gpui::test]
fn the_recorded_terminal_replays_beside_the_blocks(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    click(&model, visual, "logs-surface-terminal");
    assert_eq!(
        logs(&model, visual, |state| state.surface),
        Surface::Terminal
    );
    assert!(there(visual, "logs-terminal"));
    let lines = logs(&model, visual, |state| {
        state.recording.as_ref().map_or(0, |(_, lines)| lines.len())
    });
    assert!(lines > 0, "the recorded output is there");
    click(&model, visual, "logs-play");
    assert!(logs(&model, visual, |state| state.playing.is_some()));
    assert!(logs(&model, visual, |state| state.cursor.is_some()));
    click(&model, visual, "logs-play");
    click(&model, visual, "logs-surface-blocks");
    assert_eq!(logs(&model, visual, |state| state.surface), Surface::Blocks);
}

#[gpui::test]
fn the_other_screens_arrive_at_the_run_and_the_moment_they_mean(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Explorer, 1440.0, 900.0);
    let (execution, agent, at) = logs(&model, visual, |state| {
        let run = &state.book.runs[state.book.run(FAILED).unwrap()];
        let failure = run
            .blocks
            .iter()
            .find(|block| block.level == Level::Error)
            .unwrap();
        (
            run.data.execution_id.clone().unwrap(),
            run.data.agent_id.clone(),
            failure.at + 10,
        )
    });

    // An event of the history in Pulsations: that agent, at that moment.
    model.update(visual, |model, cx| {
        model.want_log(
            Wanted::Moment {
                execution: execution.clone(),
                agent: Some(agent.clone()),
                at,
            },
            cx,
        );
    });
    settle(&model, visual);
    assert_eq!(opened(&model, visual).as_deref(), Some(FAILED));
    let level = logs(&model, visual, |state| {
        state.selected_block().map(|block| block.level)
    });
    assert_eq!(level, Some(Level::Error), "the failure is the step chosen");
    assert!(
        logs(&model, visual, |state| state.cursor.is_some()),
        "a moment of the history is replayed"
    );

    // The Forge and the Home ask for an execution: the run going on, or the last.
    model.update(visual, |model, cx| {
        model.close_log(cx);
        model.want_log(Wanted::Execution(execution.clone()), cx);
    });
    settle(&model, visual);
    let of_execution = logs(&model, visual, |state| {
        state.run().and_then(|run| run.data.execution_id.clone())
    });
    assert_eq!(of_execution.as_deref(), Some(execution.as_str()));

    // The dock names a run of the orchestration.
    model.update(visual, |model, cx| {
        model.close_log(cx);
        model.want_log(Wanted::AgentRun(FAILED.to_owned()), cx);
    });
    settle(&model, visual);
    assert_eq!(opened(&model, visual).as_deref(), Some(FAILED));
}

#[gpui::test]
fn without_room_for_the_panel_the_whole_output_opens_in_place_of_the_blocks(
    cx: &mut TestAppContext,
) {
    let _motion = reduced();
    // Too narrow for the panel even with the projects closed (`N211`); opened so from the start,
    // as a painted element stays known to the test window.
    let (model, visual) = open(cx, Shot::Run, 1000.0, 800.0);
    assert!(!there(visual, "logs-panel"));
    model.update(visual, |model, cx| {
        let key = model
            .logs_v4
            .run()
            .and_then(|run| run.blocks.iter().find(|block| block.level == Level::Error))
            .map(|block| block.key)
            .unwrap();
        model.open_full_output(key, cx);
    });
    settle(&model, visual);
    assert!(there(visual, "logs-full-back"), "the output took the place");
    press(&model, visual, "escape");
    assert!(!logs(&model, visual, |state| state.full_output));
    assert!(opened(&model, visual).is_some(), "still on the run");
}

#[gpui::test]
fn the_wheel_over_the_tape_of_a_run_of_a_second_zooms_without_breaking(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    model.update(visual, |model, cx| {
        let index = model.logs_v4.run_index().unwrap();
        let book = std::rc::Rc::make_mut(&mut model.logs_v4.book);
        let start = book.runs[index].data.start_ms;
        book.runs[index].data.end_ms = Some(start + 1_000);
        cx.notify();
    });
    settle(&model, visual);
    wheel(&model, visual, "logs-tape", 240.0);
    wheel(&model, visual, "logs-tape", -240.0);
    assert!(opened(&model, visual).is_some());
}

#[gpui::test]
fn the_arrows_still_walk_the_run_after_a_button_was_clicked(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    click(&model, visual, "logs-run-previous");
    assert!(logs(&model, visual, |state| state.cursor.is_none()));
    // Back from the end of the run, to the step before.
    press(&model, visual, "left");
    assert!(
        logs(&model, visual, |state| state.cursor.is_some()),
        "the arrow went to a step"
    );
}

#[gpui::test]
fn an_arrival_with_a_run_already_open_lands_on_its_step(cx: &mut TestAppContext) {
    let motion = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(false));
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    let (execution, agent, at) = logs(&model, visual, |state| {
        let run = &state.book.runs[state.book.run(LIVE).unwrap()];
        (
            run.data.execution_id.clone().unwrap(),
            run.data.agent_id.clone(),
            run.blocks.last().unwrap().at + 10,
        )
    });
    model.update(visual, |model, cx| {
        model.want_log(
            Wanted::Moment {
                execution,
                agent: Some(agent),
                at,
            },
            cx,
        );
    });
    settle(&model, visual);
    assert_eq!(opened(&model, visual).as_deref(), Some(LIVE));
    assert!(logs(&model, visual, |state| state.selected.is_some()));
    assert!(logs(&model, visual, |state| state.cursor.is_some()));
    drop(motion);
}

/// A week that changes under the screen, as a project does while its agents work.
struct Week {
    reading: std::sync::Mutex<LogsReading>,
    events: std::sync::Mutex<Vec<LogEvent>>,
}

impl LogsBackend for Week {
    fn observability(&self) -> LogsFuture<LogsSnapshot> {
        Box::pin(std::future::pending())
    }

    fn execution_snapshot(&self, _: String) -> LogsFuture<LlmExecutionSnapshot> {
        Box::pin(std::future::pending())
    }

    fn reading(&self, _: String, _: String) -> LogsFuture<LogsReading> {
        let reading = self.reading.lock().unwrap().clone();
        Box::pin(async move { Ok(reading) })
    }

    fn run(&self, _: String, run_id: String) -> LogsFuture<LogRunDetail> {
        let events = self.events.lock().unwrap().clone();
        Box::pin(async move {
            Ok(LogRunDetail {
                run_id,
                events,
                prompt: None,
                recorded: false,
            })
        })
    }

    fn recording(&self, _: String, _: String) -> LogsFuture<Option<Vec<LogFrame>>> {
        Box::pin(async { Ok(None) })
    }
}

fn said(order: u64, at: i64, text: &str) -> LogEvent {
    LogEvent {
        run_id: "one".into(),
        at_ms: at,
        order,
        kind: TimelineEventKind::AssistantMessage,
        text: text.into(),
        step: None,
        excerpt: None,
        source: None,
        data: None,
    }
}

#[gpui::test]
fn a_run_that_ends_while_it_is_away_is_read_again_whole(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Explorer, 1440.0, 900.0);
    let start = chrono::Utc::now().timestamp_millis() - 60_000;
    let going = LogRun {
        id: "one".into(),
        api: false,
        execution_id: None,
        number: None,
        pipeline_id: None,
        pipeline: "Manual".into(),
        branch: None,
        title: None,
        agent_id: "rio".into(),
        agent: "Rio".into(),
        role: None,
        backend: Some("codex".into()),
        model: None,
        provider: None,
        status: LogRunStatus::Running,
        start_ms: start,
        end_ms: None,
        exit_code: None,
        error: None,
        tokens: None,
        turn_tokens: Vec::new(),
        cost_usd: None,
        summary: None,
        waits: Vec::new(),
        agent_run_id: None,
    };
    let week = std::sync::Arc::new(Week {
        reading: std::sync::Mutex::new(LogsReading {
            runs: vec![going.clone()],
            events: vec![said(1, start + 10, "starting")],
            truncated: false,
        }),
        events: std::sync::Mutex::new(vec![said(1, start + 10, "starting")]),
    });
    let backend = std::sync::Arc::clone(&week);
    model.update(visual, |model, cx| {
        model.logs_v4 = LogsV4::default();
        model.logs_backend = Some(backend);
        model.workspace.update(cx, |workspace, _| {
            workspace.project_id = Some("week".into());
        });
        model.read_logs(cx);
    });
    settle(&model, visual);
    model.update(visual, |model, cx| model.open_log("one", None, None, cx));
    settle(&model, visual);
    let blocks = |state: &LogsV4| state.run().map_or(0, |run| run.blocks.len());
    assert_eq!(logs(&model, visual, blocks), 1);

    // It ends, with one thing more said.
    let done = vec![said(1, start + 10, "starting"), said(2, start + 20, "done")];
    *week.reading.lock().unwrap() = LogsReading {
        runs: vec![LogRun {
            status: LogRunStatus::Done,
            end_ms: Some(start + 30),
            ..going
        }],
        events: done.clone(),
        truncated: false,
    };
    *week.events.lock().unwrap() = done;
    model.update(visual, |model, cx| model.read_logs(cx));
    settle(&model, visual);
    assert_eq!(logs(&model, visual, blocks), 2);
}

/// The cards of the blocks keep the margins of the screen, and the minimap has its own room.
#[gpui::test]
fn the_blocks_stand_clear_of_the_edges_and_of_the_minimap(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Live, 1440.0, 900.0);
    let stage = visual.debug_bounds("logs-screen").unwrap();
    let tape = visual.debug_bounds("logs-tape").unwrap();
    let mini = visual.debug_bounds("logs-minimap").unwrap();
    let keys = logs(&model, visual, |state| {
        let run = state.run().unwrap();
        run.blocks.iter().map(|block| block.key).collect::<Vec<_>>()
    });
    let mut seen = 0;
    for key in keys {
        let Some(card) = visual.debug_bounds(leak(format!("logs-block:{key}"))) else {
            continue;
        };
        seen += 1;
        assert!(
            card.left() >= stage.left() + px(12.0),
            "{card:?} in {stage:?}"
        );
        assert!((card.left() - tape.left()).abs() <= px(2.0), "{card:?}");
        assert!(card.right() < mini.left(), "{card:?} under {mini:?}");
    }
    assert!(seen > 2, "only {seen} blocks were drawn");
}

/// What still runs reaches the present on the tape, and counts in where the time went.
#[gpui::test]
fn a_command_that_still_runs_reaches_the_present(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Live, 1440.0, 900.0);
    let (key, at) = logs(&model, visual, |state| {
        let run = state.run().unwrap();
        let block = run
            .blocks
            .iter()
            .find(|block| block.meta == "running")
            .expect("the demonstration has a command on the way");
        (block.key, block.at)
    });
    let now = crate::logs_v4::nav::now_ms();
    let window = logs(&model, visual, |state| state.tape_window(now));
    let tape = visual.debug_bounds("logs-tape").unwrap();
    let rect = crate::logs_v4::tape::step_rect(
        crate::logs_v4::data::Track::Commands,
        at,
        (now - at) / 2,
        f32::from(tape.size.width),
        window,
    );
    visual.simulate_mouse_move(
        tape.origin + point(px(rect.x + rect.w), px(rect.y + rect.h * 0.5)),
        None,
        Modifiers::default(),
    );
    settle(&model, visual);
    assert_eq!(
        logs(&model, visual, |state| state.hover),
        Some(crate::logs_v4::Hover::Step(key)),
        "halfway between its start and now"
    );
}

/// The bar of a run is two lines at both sizes: the replay with the runs of the agent beside it
/// when there is room, and what to show with how to show it.
#[gpui::test]
fn the_bar_of_a_run_keeps_what_belongs_together_on_one_line(cx: &mut TestAppContext) {
    let _motion = reduced();
    for (width, height) in [(1440.0, 900.0), (1280.0, 800.0)] {
        for shot in [Shot::Run, Shot::Live] {
            let mut own = cx.clone();
            let (model, visual) = open(&mut own, shot, width, height);
            // As the app opens at the smaller size: the projects beside, the panel away.
            if width < 1440.0 {
                model.update(visual, |model, cx| {
                    model.projects_sidebar.open = true;
                    model.set_context_rail_collapsed(true, cx);
                });
                settle(&model, visual);
            }
            let middle = |visual: &mut VisualTestContext, selector: &'static str| {
                visual.debug_bounds(selector).unwrap().center().y
            };
            let only = middle(visual, "logs-only-all");
            let surface = middle(visual, "logs-surface-blocks");
            assert!(
                (only - surface).abs() <= px(2.0),
                "{shot:?} at {width}: {only:?} and {surface:?}"
            );
            let bar = visual.debug_bounds("logs-run-bar").unwrap();
            let strip = visual.debug_bounds("logs-strip").unwrap();
            assert!(
                (bar.right() - px(12.0) - strip.right()).abs() <= px(1.0),
                "{shot:?} at {width}: {strip:?} in {bar:?}"
            );
            // The controls of the replay keep their air.
            let play = visual.debug_bounds("logs-play").unwrap();
            let back = visual.debug_bounds("logs-step-back").unwrap();
            assert!(back.left() - play.right() >= px(5.0), "{shot:?} at {width}");
            if width < 1440.0 {
                let play = middle(visual, "logs-play");
                assert!(
                    (play - strip.center().y).abs() <= px(3.0),
                    "{shot:?} at {width}: {play:?} and {strip:?}"
                );
            }
        }
    }
}

/// A key pressed and let go, as a keyboard sends it: a button with the focus answers to the second.
fn stroke(model: &Entity<AppModel>, visual: &mut VisualTestContext, key: &str) {
    press(model, visual, key);
    let keystroke = gpui::Keystroke::parse(key).unwrap();
    visual.simulate_event(gpui::KeyUpEvent { keystroke });
    settle(model, visual);
}

/// A click leaves the keyboard with the button: Space is still the replay, once, and the button
/// that was clicked does not answer to it too.
#[gpui::test]
fn space_plays_the_run_once_after_a_click_on_a_button(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    let playing = |model: &Entity<AppModel>, visual: &mut VisualTestContext| {
        logs(model, visual, |state| state.playing.is_some())
    };
    click(&model, visual, "logs-play");
    assert!(playing(&model, visual));
    stroke(&model, visual, "space");
    assert!(
        !playing(&model, visual),
        "Space stops what the click started"
    );
    click(&model, visual, "logs-surface-terminal");
    stroke(&model, visual, "space");
    assert!(playing(&model, visual));
}

/// Who walks with Tab presses the button that has the ring.
#[gpui::test]
fn space_belongs_to_the_control_the_keyboard_walked_to(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    click(&model, visual, "logs-surface-terminal");
    // Back to the control beside it, the one of the blocks.
    press(&model, visual, "shift-tab");
    stroke(&model, visual, "space");
    logs(&model, visual, |state| {
        assert_eq!(state.surface, Surface::Blocks);
        assert!(state.playing.is_none(), "the button had the key");
    });
}

/// What was clicked may leave the screen, as the row of a run and the way back do: the keys of
/// the screen still answer.
#[gpui::test]
fn the_keys_answer_when_what_was_clicked_left_the_screen(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Events, 1440.0, 900.0);
    click(&model, visual, "logs-event:0");
    assert!(opened(&model, visual).is_some());
    press(&model, visual, "space");
    assert!(logs(&model, visual, |state| state.playing.is_some()));
    click(&model, visual, "logs-back");
    assert!(opened(&model, visual).is_none());
    press(&model, visual, "/");
    let searching = model.update_in(visual, |model, window, cx| {
        let input = model.logs_v4.search.clone().unwrap();
        gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window)
    });
    assert!(searching, "/ goes to the search");
}

/// The chosen block has its ring in the list, as it has on the tape.
#[gpui::test]
fn the_chosen_block_has_a_ring_around_it(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    let key = logs(&model, visual, |state| state.selected.unwrap());
    let ring = visual
        .debug_bounds(leak(format!("logs-block-ring:{key}")))
        .expect("the chosen block is marked");
    let head = visual
        .debug_bounds(leak(format!("logs-block:{key}")))
        .unwrap();
    assert!(ring.left() < head.left() && ring.right() > head.right());
    assert!(ring.top() < head.top() && ring.bottom() > head.bottom());
}

/// While the replay goes on inside a block, the header of what is on top stays there: the list is
/// taken to the block once, and the screen knows where it stopped.
#[gpui::test]
fn the_replay_near_the_end_knows_what_is_on_top(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    let long = logs(&model, visual, |state| state.selected.unwrap());
    model.update(visual, |model, cx| {
        let end = model.logs_v4.run().unwrap().end(0);
        model.seek_log(end - 20_000, cx);
        model.logs_v4.speed = crate::logs_v4::Speed::Slow;
        model.logs_v4.playing = Some(std::time::Instant::now());
        cx.notify();
    });
    settle(&model, visual);
    assert!(logs(&model, visual, |state| state.playing.is_some()));
    assert!(
        there(visual, format!("logs-stuck:{long}")),
        "the header of the long output is on top of it"
    );
}

/// Another filter takes the list back to its top: the replay brings its block into view again.
#[gpui::test]
fn the_replay_follows_its_block_again_after_the_filter_changes(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Run, 1440.0, 900.0);
    let followed = |model: &Entity<AppModel>, visual: &VisualTestContext| {
        logs(model, visual, |state| state.followed)
    };
    model.update(visual, |model, cx| {
        let end = model.logs_v4.run().unwrap().end(0);
        model.seek_log(end - 60_000, cx);
    });
    let long = followed(&model, visual);
    assert!(long.is_some());
    click(&model, visual, "logs-only-commands");
    assert_eq!(followed(&model, visual), None);
    model.update(visual, |model, cx| {
        model.logs_v4.playing = Some(std::time::Instant::now());
        cx.notify();
    });
    settle(&model, visual);
    assert_eq!(followed(&model, visual), long);
}

/// A wait that is still open is not said to have ended, in the panel as on the tape.
#[gpui::test]
fn an_open_wait_still_goes_on(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Waiting, 1440.0, 900.0);
    let now = crate::logs_v4::nav::now_ms();
    logs(&model, visual, |state| {
        let run = state.run().unwrap();
        let wait = run.blocks.iter().find(|b| b.meta == "waiting").unwrap();
        assert!(run.going(wait));
        assert_eq!(run.span_of(wait, now), now - wait.at);
        let done = run.blocks.iter().find(|b| b.exit == Some(0)).unwrap();
        assert!(!run.going(done));
    });
}

/// Before the week is read the screen counts nothing, and its days are those of this week.
#[gpui::test]
fn while_the_week_is_read_its_days_are_already_right(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, Shot::Loading, 1440.0, 900.0);
    let now = crate::logs_v4::nav::now_ms();
    logs(&model, visual, |state| {
        assert!(!state.loaded);
        assert_eq!(
            crate::logs_v4::explore::week_start(state, now),
            now - crate::logs_v4::data::WEEK
        );
    });
    model.update(visual, |model, cx| model.seed_logs_demo(false, cx));
    settle(&model, visual);
    logs(&model, visual, |state| {
        assert!(state.loaded);
        assert_eq!(
            crate::logs_v4::explore::week_start(state, now),
            state.explorer.hours_from
        );
    });
}

#[gpui::test]
fn appearance_lote3_review_logs_segments_keep_exact_width_when_focused(cx: &mut TestAppContext) {
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::theme::{ThemeMode, ThemeTestGuard};
    let _motion = reduced();
    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        profiles::set_active(Look {
            profile,
            mode: ThemeMode::Light,
        });
        let mut own = cx.clone();
        let (model, visual) = open(&mut own, Shot::Run, 1440.0, 900.0);
        let resting = visual
            .debug_bounds("logs-surface-blocks")
            .expect("blocks segment");
        click(&model, visual, "logs-surface-terminal");
        press(&model, visual, "shift-tab");
        let focused = visual
            .debug_bounds("logs-surface-blocks")
            .expect("focused blocks segment");
        assert_eq!(
            focused.size.width,
            resting.size.width,
            "{}: Logs segment shifted width on keyboard focus ({:?} -> {:?})",
            profile.id(),
            resting.size.width,
            focused.size.width
        );
    }
}
