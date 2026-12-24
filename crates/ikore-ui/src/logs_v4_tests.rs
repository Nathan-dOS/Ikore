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
