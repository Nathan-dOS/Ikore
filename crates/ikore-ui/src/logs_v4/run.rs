//! A run (`R33`, `R37`–`R44`): who it was and its other runs, the replay, the tape of five tracks
//! and, in step with it, the blocks, with the minimap beside them.

use crate::appearance::geometry::{Side, Surface as _};
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, Context, ListOffset, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Rgba, ScrollDelta, ScrollWheelEvent, SharedString, Window, canvas, div, prelude::*, px,
};

use super::data::{self, Block, Body, Kind, Level, Line, Run, Tone, grouped};
use super::explore::agent_ink;
use super::tape::{self, Minimap, Tape, level_ink};
use super::{Drag, Hover, Only, RunRow, Speed, Surface, nav::now_ms};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::motion;
use crate::pulsations_v4::history::{Ms, duration, tokens};
use crate::pulsations_v4::lanes::short_branch;
use crate::pulsations_v4::timeline::{clock_seconds, when};
use crate::theme;
use crate::widgets::{
    ButtonVariant, StateMark, button_frame, icon, info_tip, ring, segment_track, small_icon_button,
    state_mark, text_tooltip,
};
use ikore_core::persistence_service::LogRunStatus;

/// The height of a line of output.
const LINE: f32 = 18.0;
/// Rows of the minimap are estimated, never measured: offscreen rows were never laid out.
const HEADER: f32 = 34.0;
const TURN: f32 = 28.0;

pub(crate) fn mark_of(status: LogRunStatus) -> StateMark {
    match status {
        LogRunStatus::Queued => StateMark::Queued,
        LogRunStatus::Running => StateMark::Running,
        LogRunStatus::NeedsYou => StateMark::NeedsYou,
        LogRunStatus::Quota => StateMark::WaitingQuota,
        LogRunStatus::Done => StateMark::Done,
        LogRunStatus::Failed => StateMark::Failed,
        LogRunStatus::Cancelled => StateMark::Cancelled,
    }
}

pub(crate) fn status_words(status: LogRunStatus) -> &'static str {
    match status {
        LogRunStatus::Queued => "queued",
        LogRunStatus::Running => "running",
        LogRunStatus::NeedsYou => "needs you",
        LogRunStatus::Quota => "waiting for quota",
        LogRunStatus::Done => "done",
        LogRunStatus::Failed => "failed",
        LogRunStatus::Cancelled => "cancelled",
    }
}

fn status_inks(status: LogRunStatus) -> (Rgba, Rgba) {
    match status {
        LogRunStatus::Running => (theme::running(), theme::running_soft()),
        LogRunStatus::NeedsYou => (theme::needs(), theme::needs_soft()),
        LogRunStatus::Quota => (theme::warning(), theme::warning_soft()),
        LogRunStatus::Done => (theme::success(), theme::success_soft()),
        LogRunStatus::Failed => (theme::danger(), theme::danger_soft()),
        LogRunStatus::Queued | LogRunStatus::Cancelled => {
            (theme::text_muted(), theme::surface_raised())
        }
    }
}

pub(crate) fn status_chip(status: LogRunStatus) -> AnyElement {
    let (ink, soft) = status_inks(status);
    div()
        .flex_shrink_0()
        .h(px(20.0))
        .px(px(8.0))
        .rounded_full()
        .bg(soft)
        .flex()
        .items_center()
        .text_size(px(12.0))
        .text_color(theme::words(ink))
        .child(status_words(status))
        .into_any_element()
}

/// The role of an agent, when the app knows it.
pub(crate) fn role_words(run: &Run) -> Option<&'static str> {
    Some(match run.data.role.as_deref()? {
        "intake_router" => "Intake",
        "task_specifier" => "Specification",
        "contract_agent" => "Contract",
        "backend_agent" => "Code",
        "test_agent" => "Tests",
        "integrator" => "Review",
        "learning_agent" => "Learning",
        "feature_agent" => "Feature",
        "visualizer" => "Visualizer",
        "notes_scribe" => "Writing",
        "documentation_reconciler" => "Docs",
        _ => return None,
    })
}

pub(crate) fn run_view(
    model: &mut AppModel,
    narrow: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.logs_v4;
    // The old run leaves to one side and the new one comes from the other.
    let (shift, shown) = state.slide.as_ref().map_or((0.0, 1.0), |slide| {
        let passed = Instant::now().saturating_duration_since(slide.since);
        if slide.next.is_some() {
            let t = (passed.as_secs_f32() / super::LEAVES.as_secs_f32()).clamp(0.0, 1.0);
            (-slide.direction * 38.0 * t * t, 1.0 - t)
        } else {
            let t = motion::ease_page(
                (passed.saturating_sub(super::LEAVES).as_secs_f32() / super::ENTERS.as_secs_f32())
                    .clamp(0.0, 1.0),
            );
            (slide.direction * 38.0 * (1.0 - t), t)
        }
    });
    let head = head(model, cx);
    let bar = bar(model, cx);
    let tape = tape_box(model, cx);
    let body = run_body(model, narrow, cx);
    div()
        .id("logs-run")
        .debug_selector(|| "logs-run".into())
        .size_full()
        .min_h_0()
        .flex()
        .flex_col()
        .child(head)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .left(px(shift))
                .opacity(shown)
                .flex()
                .flex_col()
                .child(bar)
                .child(tape)
                .child(body),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ head

fn pill(
    id: &'static str,
    glyph: Icon,
    words: String,
    edge: Rgba,
    cx: &mut Context<AppModel>,
    act: impl Fn(&mut AppModel, &mut Window, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex_shrink_0()
        .h(px(30.0))
        .pl(px(9.0))
        .pr(px(12.0))
        .rounded_full()
        .border_1()
        .border_color(edge)
        .bg(theme::surface())
        .shadow(theme::card_shadow())
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .tab_index(0)
        .hover(|s| s.bg(theme::surface_hover()))
        .focus_visible(|s| s.border_color(theme::accent()))
        .on_click(cx.listener(move |model, _, window, cx| act(model, window, cx)))
        .child(icon(glyph, px(13.0), theme::text_muted()))
        .child(words)
        .into_any_element()
}

fn head(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let Some(run) = state.run() else {
        return div().into_any_element();
    };
    let about = [
        role_words(run).map(str::to_owned),
        Some(run.model()),
        Some(format!("CLI {}", run.cli())),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let branch = run
        .data
        .branch
        .as_deref()
        .map(short_branch)
        .map(str::to_owned);
    let chip_words = match branch {
        Some(branch) => format!("{} · {branch}", run.label()),
        None => run.label(),
    };
    div()
        .id("logs-run-head")
        .debug_selector(|| "logs-run-head".into())
        .flex_shrink_0()
        .px(px(12.0))
        .pt(px(8.0))
        .pb(px(6.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(10.0))
        .gap_y(px(6.0))
        .child(pill(
            "logs-back",
            Icon::ChevronLeft,
            "Explorer".into(),
            theme::border_strong(),
            cx,
            |model, _, cx| model.close_log(cx),
        ))
        .children(state.visit.map(|from| {
            pill(
                "logs-visit",
                Icon::ChevronLeft,
                format!("Back to {}", from.short_label()),
                theme::mix(theme::running(), theme::border_strong(), 0.55),
                cx,
                move |model, _, cx| {
                    model.logs_v4.visit = None;
                    model.select_view(from, cx);
                },
            )
        }))
        .child(
            div()
                .min_w(px(96.0))
                .flex_shrink()
                .flex()
                .items_center()
                .gap(px(8.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(
                    div()
                        .flex_shrink_0()
                        .size(px(10.0))
                        .rounded(px(3.0))
                        .bg(agent_ink(run)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(15.0))
                        .font_weight(theme::strong())
                        .child(run.data.agent.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(theme::text_muted())
                        .child(about),
                ),
        )
        .child(
            div()
                .id("logs-run-execution")
                .debug_selector(|| "logs-run-execution".into())
                .flex_shrink_0()
                .h(px(24.0))
                .px(px(9.0))
                .rounded_full()
                .border_1()
                .border_color(theme::border_strong())
                .control_edge(None)
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .cursor_pointer()
                .tab_index(0)
                .hover(|s| s.bg(theme::surface_hover()))
                .focus_visible(|s| s.bg(theme::surface_hover()))
                .tooltip(text_tooltip("See this execution in Pulsations"))
                .on_click(cx.listener(|model, _, window, cx| {
                    model.see_log_in_pulsations(window, cx);
                }))
                .child(icon(Icon::Activity, px(13.0), theme::text_muted()))
                .child(chip_words),
        )
        .child(status_chip(run.data.status))
        .into_any_element()
}

// ------------------------------------------------------------------ replay bar

/// How many runs of the agent the strip shows, with the open one among them.
const STRIP: usize = 15;

/// The runs of the same agent, one square each, with the way to the one before and after.
fn strip(model: &AppModel, run: &data::Run, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let book = &state.book;
    let runs = book.of_agent(&run.data.agent_id);
    let at = state
        .run_index()
        .and_then(|open| runs.iter().position(|run| *run == open))
        .unwrap_or(0);
    let from = at.saturating_sub(8).min(runs.len().saturating_sub(STRIP));
    let squares = runs
        .iter()
        .skip(from)
        .take(STRIP)
        .enumerate()
        .map(|(place, index)| {
            let other = &book.runs[*index];
            let mine = state.run_index() == Some(*index);
            let ink = match other.data.status {
                LogRunStatus::Done => theme::mix(theme::text(), theme::surface(), 0.38),
                LogRunStatus::Failed => theme::danger(),
                LogRunStatus::Running => theme::running(),
                LogRunStatus::NeedsYou => theme::needs(),
                LogRunStatus::Quota => theme::warning(),
                LogRunStatus::Queued => theme::border_strong(),
                LogRunStatus::Cancelled => theme::surface(),
            };
            let cancelled = other.data.status == LogRunStatus::Cancelled;
            let id = other.data.id.clone();
            let tip = format!(
                "{} · {} · {}",
                other.label(),
                when(other.data.start_ms, now_ms()),
                status_words(other.data.status)
            );
            let index = *index;
            div()
                .id(("logs-strip-run", index))
                .debug_selector(move || format!("logs-strip-run:{place}"))
                .flex_shrink_0()
                .p(px(1.0))
                .rounded(px(5.0))
                .control_corners()
                .border_2()
                .border_color(if mine {
                    theme::accent().into()
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .tooltip(text_tooltip(tip))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.open_log(&id, None, None, cx);
                }))
                .child(div().w(px(11.0)).h(px(12.0)).rounded(px(3.0)).bg(ink).when(
                    cancelled,
                    |square| {
                        square
                            .border_1()
                            .border_dashed()
                            .border_color(theme::gray())
                    },
                ))
        })
        .collect::<Vec<_>>();
    let previous = small_icon_button(
        "logs-run-previous",
        Icon::ChevronLeft,
        "Run before",
        at > 0,
        cx,
        |model, _, cx| model.step_log_run(-1, cx),
    );
    let next = small_icon_button(
        "logs-run-next",
        Icon::ChevronRight,
        "Run after",
        at + 1 < runs.len(),
        cx,
        |model, _, cx| model.step_log_run(1, cx),
    );
    div()
        .id("logs-strip")
        .debug_selector(|| "logs-strip".into())
        // It grows to the right edge; an automatic margin would take the gaps out of the line.
        .flex_grow()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(1.0))
        .child(
            div()
                .mr(px(4.0))
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(format!("runs of {}", run.data.agent)),
        )
        .child(previous)
        .children(squares)
        .child(next)
        .into_any_element()
}

fn choice(id: SharedString, words: &'static str, on: bool) -> gpui::Stateful<gpui::Div> {
    let selector = id.clone();
    super::ringed(
        div().id(id).debug_selector(move || selector.to_string()),
        on,
    )
    .h(px(24.0))
    .flex()
    .items_center()
    .gap(px(5.0))
    .text_size(px(12.0))
    .child(words)
}

pub(crate) fn play_button_frame(playing: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id("logs-play")
        .debug_selector(|| "logs-play".into())
        .flex_shrink_0()
        .size(px(28.0))
        .rounded(px(7.0))
        .control_corners()
        .border_1()
        .border_color(theme::border_strong())
        .control_space(0., 0., theme::accent())
        .bg(theme::surface_raised())
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tab_index(0)
        .hover(|s| s.bg(theme::surface_hover()))
        .when(crate::appearance::profiles::active().is_v4(), |s| {
            s.focus_visible(|s| s.border_color(theme::accent()))
        })
        .tooltip(text_tooltip(if playing {
            "Pause"
        } else {
            "Play the run back"
        }))
}

fn bar(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let Some(run) = state.run() else {
        return div().into_any_element();
    };
    let now = now_ms();
    let total = run.lasted(now);
    let live = run.live();
    let words: (String, String) = match state.cursor {
        Some(at) => (
            clock_seconds(at),
            format!(
                " · +{} of {}",
                data::elapsed(at - run.data.start_ms),
                data::elapsed(total)
            ),
        ),
        None if live => ("live".into(), format!(" · {}", data::elapsed(total))),
        None => (
            data::elapsed(total),
            format!(
                " · {}–{}",
                clock_seconds(run.data.start_ms),
                clock_seconds(run.end(now))
            ),
        ),
    };
    let playing = state.playing.is_some();
    let play = play_button_frame(playing)
        .on_click(cx.listener(|model, _, _, cx| model.play_log(cx)))
        .child(icon(
            if playing { Icon::Pause } else { Icon::Play },
            px(14.0),
            theme::text(),
        ));
    let speed = segment_track(div().flex_shrink_0())
        .p(px(2.0))
        .children(Speed::ALL.map(|speed| {
            choice(
                format!("logs-speed-{}", speed.words()).into(),
                speed.words(),
                state.speed == speed,
            )
            .on_click(cx.listener(move |model, _, _, cx| {
                model.logs_v4.speed = speed;
                cx.notify();
            }))
        }));
    let live_button = live.then(|| {
        let following = state.cursor.is_none() && state.follow;
        div()
            .id("logs-live")
            .debug_selector(|| "logs-live".into())
            .flex_shrink_0()
            .h(px(24.0))
            .px(px(9.0))
            .rounded_full()
            .border_1()
            .border_color(if following {
                theme::mix(theme::running(), theme::border_strong(), 0.55)
            } else {
                theme::border_strong()
            })
            .when(following, |b| b.bg(theme::running_soft()))
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(px(12.0))
            .text_color(if following {
                theme::running()
            } else {
                theme::text_muted()
            })
            .cursor_pointer()
            .tab_index(0)
            .focus_visible(|s| s.border_color(theme::accent()))
            .tooltip(text_tooltip("Back to what is happening now"))
            .on_click(cx.listener(|model, _, _, cx| model.go_live_log(cx)))
            .child(state_mark("logs-live-mark", StateMark::Running, px(10.0)))
            .child("Live")
    });
    let only = segment_track(div().flex_shrink_0())
        .p(px(2.0))
        .children(Only::ALL.map(|only| {
            choice(
                format!("logs-only-{}", only.words().to_lowercase()).into(),
                only.words(),
                state.only == only,
            )
            .on_click(cx.listener(move |model, _, _, cx| model.set_log_only(only, cx)))
        }));
    let surface = segment_track(div().flex_shrink_0())
        .p(px(2.0))
        .child(
            super::ringed(
                div()
                    .id("logs-surface-blocks")
                    .debug_selector(|| "logs-surface-blocks".into()),
                state.surface == Surface::Blocks,
            )
            .h(px(24.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(px(12.0))
            .on_click(cx.listener(|model, _, _, cx| {
                model.set_log_surface(Surface::Blocks, cx);
            }))
            .child(icon(Icon::Trace, px(13.0), theme::text_muted()))
            .child("Blocks"),
        )
        .child(
            super::ringed(
                div()
                    .id("logs-surface-terminal")
                    .debug_selector(|| "logs-surface-terminal".into()),
                state.surface == Surface::Terminal,
            )
            .h(px(24.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(px(12.0))
            .on_click(cx.listener(|model, _, _, cx| {
                model.set_log_surface(Surface::Terminal, cx);
            }))
            .child(icon(Icon::Terminal, px(13.0), theme::text_muted()))
            .child("Terminal"),
        );
    // At the right of the replay, or on its own line when the window is too narrow for both.
    let strip = strip(model, run, cx);
    let replay = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(play)
        .child(small_icon_button(
            "logs-step-back",
            Icon::StepBack,
            "Step before",
            true,
            cx,
            |model, _, cx| model.step_log_event(-1, cx),
        ))
        .child(small_icon_button(
            "logs-step-forward",
            Icon::StepForward,
            "Step after",
            true,
            cx,
            |model, _, cx| model.step_log_event(1, cx),
        ))
        .child(
            div()
                // Room for the digits that change, so nothing beside them moves.
                .min_w(px(if live { 128.0 } else { 150.0 }))
                .pr(px(8.0))
                .flex()
                .font_family(theme::code_font())
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .child(div().text_color(theme::text()).child(words.0))
                .child(words.1),
        )
        .child(speed)
        .children(live_button)
        .child(strip);
    let filters = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(only)
        .child(div().flex_1())
        .child(info_tip(
            "logs-tape-help",
            "The tape shows where the time of the run went, track by track, and the tokens of each \
             turn. The wheel zooms it, a double click shows the whole run again and dragging moves \
             the replay. The clear band is what the blocks below show.",
        ))
        .child(surface);
    div()
        .id("logs-run-bar")
        .debug_selector(|| "logs-run-bar".into())
        .flex_shrink_0()
        .px(px(12.0))
        .pt(px(4.0))
        .pb(px(6.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(replay)
        .child(filters)
        .into_any_element()
}

// ------------------------------------------------------------------ tape

/// The rows of the list that are on screen.
fn seen_rows(model: &AppModel) -> (usize, usize) {
    let list = &model.logs_v4.blocks_list;
    let top = list.logical_scroll_top().item_ix;
    let bottom = list.viewport_bounds().bottom();
    let mut count = 0;
    while top + count < model.logs_v4.rows.len() {
        match list.bounds_for_item(top + count) {
            Some(bounds) if bounds.top() < bottom => count += 1,
            _ => break,
        }
    }
    (top, count.max(1))
}

/// The stretch of the run the blocks on screen cover.
fn band(model: &AppModel, seen: (usize, usize), now: Ms) -> Option<(Ms, Ms)> {
    let run = model.logs_v4.run()?;
    let rows = &model.logs_v4.rows;
    rows.iter()
        .skip(seen.0)
        .take(seen.1)
        .filter_map(|row| match row {
            RunRow::Block(index) => run.blocks.get(*index),
            _ => None,
        })
        .fold(None, |range: Option<(Ms, Ms)>, block| {
            let end = block.at + run.span_of(block, now);
            Some(range.map_or((block.at, end), |(a, b)| (a.min(block.at), b.max(end))))
        })
}

fn tape_of(model: &AppModel, now: Ms) -> Option<Tape> {
    let state = &model.logs_v4;
    let run = state.run_index()?;
    let beat = (!motion::reduced_motion()).then(|| {
        let phase = (now % 1_500) as f32 / 1_500.0;
        (phase * std::f32::consts::TAU).sin() * 0.5 + 0.5
    });
    Some(Tape {
        book: Rc::clone(&state.book),
        run,
        window: state.tape_window(now),
        now,
        band: band(model, seen_rows(model), now),
        selected: state.selected,
        hovered: match state.hover {
            Some(Hover::Step(key)) => Some(key),
            _ => None,
        },
        cursor: state.cursor,
        beat,
    })
}

fn tape_box(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let now = now_ms();
    let Some(picture) = tape_of(model, now) else {
        return div().into_any_element();
    };
    let bounds = model.logs_v4.tape_bounds.clone();
    div()
        .id("logs-tape")
        .debug_selector(|| "logs-tape".into())
        .flex_shrink_0()
        .mx(px(12.0))
        .h(px(tape::HEIGHT))
        .rounded(px(9.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface())
        .overflow_hidden()
        .cursor_crosshair()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, event: &MouseDownEvent, window, cx| {
                model.shell_focus.focus(window);
                model.press_on_tape(event, cx);
            }),
        )
        .on_mouse_move(cx.listener(|model, event: &MouseMoveEvent, _, cx| {
            model.move_on_tape(event, cx);
        }))
        .on_hover(cx.listener(|model, inside: &bool, _, cx| {
            if !inside && model.logs_v4.drag.is_none() {
                model.logs_v4.hover = None;
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|model, _: &MouseUpEvent, _, _| model.logs_v4.drag = None),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|model, _: &MouseUpEvent, _, _| model.logs_v4.drag = None),
        )
        .on_scroll_wheel(cx.listener(|model, event: &ScrollWheelEvent, _, cx| {
            model.zoom_tape(event, cx);
            cx.stop_propagation();
        }))
        .child(
            canvas(
                move |area, _, _| bounds.set(area),
                move |area, _, window, cx| picture.paint(area, window, cx),
            )
            .size_full(),
        )
        .into_any_element()
}

impl AppModel {
    fn tape_hit(&self, position: gpui::Point<gpui::Pixels>) -> Option<u64> {
        let area = self.logs_v4.tape_bounds.get();
        tape_of(self, now_ms())?.hit(
            f32::from(position.x - area.origin.x),
            f32::from(position.y - area.origin.y),
            f32::from(area.size.width),
        )
    }

    pub(crate) fn press_on_tape(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if event.click_count >= 2 {
            self.logs_v4.window = None;
            self.logs_v4.drag = None;
            cx.notify();
            return;
        }
        if let Some(key) = self.tape_hit(event.position) {
            self.choose_log_block(key, true, cx);
            return;
        }
        let area = self.logs_v4.tape_bounds.get();
        let x = f32::from(event.position.x - area.origin.x);
        if x < tape::LABELS {
            return;
        }
        if event.modifiers.shift {
            self.logs_v4.drag = Some(Drag::Pan {
                x,
                window: self.logs_v4.tape_window(now_ms()),
            });
        } else {
            self.logs_v4.drag = Some(Drag::Cursor);
            let at = self.tape_moment(event.position.x, now_ms());
            self.seek_log(at, cx);
        }
    }

    pub(crate) fn move_on_tape(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let now = now_ms();
        self.logs_v4.pointer = event.position;
        if event.pressed_button != Some(MouseButton::Left) {
            self.logs_v4.drag = None;
        }
        match self.logs_v4.drag {
            Some(Drag::Cursor) => {
                let at = self.tape_moment(event.position.x, now);
                self.seek_log(at, cx);
            }
            Some(Drag::Pan { x, window }) => {
                let area = self.logs_v4.tape_bounds.get();
                let room = (f32::from(area.size.width) - tape::LABELS - 10.0).max(1.0);
                let moved = f32::from(event.position.x - area.origin.x) - x;
                let by = -(moved / room * (window.1 - window.0) as f32) as Ms;
                self.logs_v4.window = Some((window.0 + by, window.1 + by));
                cx.notify();
            }
            _ => {
                let hit = self.tape_hit(event.position).map(Hover::Step);
                if self.logs_v4.hover != hit {
                    self.logs_v4.hover = hit;
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn zoom_tape(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let now = now_ms();
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        let down = match event.delta {
            ScrollDelta::Pixels(delta) => f32::from(delta.y),
            ScrollDelta::Lines(delta) => delta.y * 40.0,
        };
        if down == 0.0 {
            return;
        }
        let (start, end) = (run.data.start_ms, run.end(now));
        let room = ((end - start) / 40).max(500);
        let full = (start - room, end + room);
        let window = self.logs_v4.tape_window(now);
        let at = self.tape_moment(event.position.x, now);
        // Wheel down shows more time, wheel up less.
        let factor = (-down * 0.0016).exp();
        let span = ((window.1 - window.0) as f32 * factor) as Ms;
        let most = full.1 - full.0;
        let span = span.clamp(most.min(4_000), most);
        let share = (at - window.0) as f32 / (window.1 - window.0).max(1) as f32;
        let mut from = at - (span as f32 * share) as Ms;
        from = from.clamp(full.0, full.1 - span);
        self.logs_v4.window = (span < full.1 - full.0).then_some((from, from + span));
        cx.notify();
    }
}

// ------------------------------------------------------------------ blocks

fn glyph_of(kind: Kind) -> Icon {
    match kind {
        Kind::Request | Kind::Read => Icon::FileText,
        Kind::Message | Kind::Answer => Icon::MessageSquare,
        Kind::Search => Icon::Search,
        Kind::Subagent => Icon::GitBranch,
        Kind::Web => Icon::Link,
        Kind::Plan => Icon::ListTodo,
        Kind::Tool => Icon::Zap,
        Kind::Edit => Icon::Pencil,
        Kind::Delivered => Icon::Send,
        Kind::Command | Kind::Output => Icon::Terminal,
        Kind::Refused => Icon::Lock,
        Kind::Sky => Icon::Sparkles,
        Kind::Mcp => Icon::Plug,
        Kind::Compaction => Icon::Layers,
        Kind::ApiError | Kind::Error => Icon::TriangleAlert,
        Kind::Notice => Icon::Info,
        Kind::Quota => Icon::Clock,
        Kind::Wait => Icon::Pause,
    }
}

pub(crate) fn line_ink(tone: Tone) -> Rgba {
    match tone {
        Tone::Plain => theme::text(),
        Tone::Muted => theme::text_subtle(),
        Tone::Good => theme::success(),
        Tone::Bad => theme::danger(),
        Tone::Warn => theme::words(theme::warning()),
        Tone::Prompt => theme::accent(),
        Tone::Added => theme::text(),
        Tone::Removed => theme::text(),
    }
}

/// Output in the letters of a terminal, with line numbers when they help.
pub(crate) fn code_box(lines: &[Line], numbered: bool) -> gpui::Div {
    div()
        .rounded(px(7.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::bg())
        .py(px(6.0))
        .font_family(theme::code_font())
        // The size of the panel: a path with its line number fits beside the minimap.
        .text_size(px(11.5))
        .line_height(px(LINE))
        .children(lines.iter().enumerate().map(|(index, line)| {
            let gap = line.tone == Tone::Muted && line.text.starts_with('…');
            div()
                .w_full()
                .px(px(10.0))
                .flex()
                .when(line.tone == Tone::Added, |row| {
                    row.bg(theme::diff_ground(
                        theme::success(),
                        theme::mix(theme::success(), theme::bg(), 0.14),
                    ))
                })
                .when(line.tone == Tone::Removed, |row| {
                    row.bg(theme::diff_ground(
                        theme::danger(),
                        theme::mix(theme::danger(), theme::bg(), 0.14),
                    ))
                })
                .when(gap, |row| row.bg(theme::surface_raised()).italic())
                .when(numbered, |row| {
                    row.child(
                        div()
                            .w(px(34.0))
                            .flex_shrink_0()
                            .text_color(theme::text_subtle())
                            .child((index + 1).to_string()),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_color(line_ink(line.tone))
                        .child(if line.text.is_empty() {
                            SharedString::from(" ")
                        } else {
                            SharedString::from(line.text.clone())
                        }),
                )
        }))
}

pub(crate) fn body_button_frame(id: String) -> gpui::Stateful<gpui::Div> {
    let selector = id.clone();
    button_frame(
        div()
            .id(SharedString::from(id))
            .debug_selector(move || selector.clone())
            .tab_index(0),
        ButtonVariant::Secondary,
        true,
    )
    .h(px(24.0))
    .button_space(8., 0.)
    .gap(px(6.0))
    .rounded(px(theme::RADIUS_BTN))
    .control_corners()
    .text_size(px(12.0))
}

/// A button of a block body, with its icon.
pub(crate) fn body_button(
    id: String,
    glyph: Icon,
    words: String,
    cx: &mut Context<AppModel>,
    act: impl Fn(&mut AppModel, &mut Window, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    body_button_frame(id)
        .on_click(cx.listener(move |model, _, window, cx| {
            cx.stop_propagation();
            act(model, window, cx);
        }))
        .child(icon(glyph, px(12.0), theme::text_muted()))
        .child(words)
        .into_any_element()
}

fn actions(buttons: Vec<AnyElement>) -> gpui::Div {
    div()
        .mt(px(8.0))
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .children(buttons)
}

/// What a block shows when open; the panel shows the same under `Output`.
pub(crate) fn body(block: &Block, place: &str, cx: &mut Context<AppModel>) -> AnyElement {
    let key = block.key;
    let id = |name: &str| format!("{place}-{name}:{key}");
    let base = div().flex().flex_col();
    match &block.body {
        Body::None => base.into_any_element(),
        Body::Text(text) => base
            .whitespace_normal()
            .child(text.clone())
            .into_any_element(),
        Body::Lines(lines) => {
            let numbered = block.kind == Kind::Request;
            let buttons = (block.kind == Kind::Edit)
                .then(|| block.files.first().cloned())
                .flatten()
                .map(|file| {
                    body_button(
                        id("file"),
                        Icon::FolderOpen,
                        "Open the file".into(),
                        cx,
                        move |model, _, cx| model.open_log_file(&file, cx),
                    )
                });
            base.child(code_box(lines, numbered))
                .children(buttons.map(|button| actions(vec![button])))
                .into_any_element()
        }
        Body::Big(big) => {
            let numbered = block.kind == Kind::Request;
            let words = format!(
                "Open the full output ({} lines)",
                grouped(big.all.len() as u64)
            );
            let open = body_button(
                id("full"),
                Icon::ScrollText,
                words,
                cx,
                move |model, _, cx| {
                    model.open_full_output(key, cx);
                },
            );
            base.child(code_box(&big.shown(), numbered))
                .child(actions(vec![open]))
                .into_any_element()
        }
        Body::Refused { why, advice } => {
            let improve = body_button(
                id("improve"),
                Icon::Pencil,
                "Improve the agent's request".into(),
                cx,
                |model, _, cx| model.see_log_on_canvas(cx),
            );
            let permissions = body_button(
                id("permissions"),
                Icon::Lock,
                "See the permissions".into(),
                cx,
                |model, window, cx| {
                    model.open_settings(Some(crate::settings::SettingsPage::Permissions), cx);
                    let _ = window;
                },
            );
            base.whitespace_normal()
                .child(format!(
                    "The app refused it: {why}. The agent went on without it."
                ))
                .child(
                    div()
                        .mt(px(8.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .card_corners()
                        .border_1()
                        .border_color(theme::border())
                        .frame()
                        .bg(theme::surface_raised())
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .font_weight(theme::strong())
                                .child("To improve its request:"),
                        )
                        .child(advice.clone()),
                )
                .child(actions(vec![improve, permissions]))
                .into_any_element()
        }
        Body::Wait { open } => {
            let words = if *open {
                "The agent is waiting for you now."
            } else {
                "The agent waited for you here."
            };
            let see = body_button(
                id("wait"),
                Icon::Activity,
                if *open {
                    "Open the checkpoint in Pulsations".into()
                } else {
                    "See in Pulsations".into()
                },
                cx,
                |model, window, cx| model.see_log_in_pulsations(window, cx),
            );
            base.child(words)
                .child(actions(vec![see]))
                .into_any_element()
        }
        Body::Notes(notes) => {
            let see = body_button(
                id("sky"),
                Icon::Sparkles,
                "See in the Observatory".into(),
                cx,
                |model, _, cx| model.see_log_in_observatory(cx),
            );
            base.gap(px(3.0))
                .children(notes.iter().map(|note| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .size(px(6.0))
                                .rounded_full()
                                .bg(theme::accent()),
                        )
                        .child(div().min_w_0().truncate().child(note.clone()))
                }))
                .child(actions(vec![see]))
                .into_any_element()
        }
    }
}

/// An estimate of how tall a body is, for the minimap and for the way it opens.
fn body_height(block: &Block) -> f32 {
    match &block.body {
        Body::None => 0.0,
        Body::Text(text) => 14.0 + (1 + text.len() / 100) as f32 * 19.0,
        Body::Lines(lines) => {
            lines.len() as f32 * LINE + 26.0 + if block.kind == Kind::Edit { 32.0 } else { 0.0 }
        }
        Body::Big(big) => (big.shown().len()) as f32 * LINE + 58.0,
        Body::Refused { .. } => 126.0,
        Body::Wait { .. } => 62.0,
        Body::Notes(notes) => notes.len() as f32 * 20.0 + 46.0,
    }
}

fn row_height(model: &AppModel, run: &Run, row: RunRow) -> f32 {
    match row {
        RunRow::Turn(_) => TURN,
        RunRow::Empty => 80.0,
        RunRow::Block(index) => {
            let Some(block) = run.blocks.get(index) else {
                return 0.0;
            };
            let message = matches!(block.kind, Kind::Message | Kind::Answer);
            let head = HEADER
                + if message {
                    (block.title.len() / 110) as f32 * 19.0
                } else {
                    0.0
                };
            head + 8.0
                + if model.logs_v4.is_open(block) {
                    body_height(block)
                } else {
                    0.0
                }
        }
    }
}

/// The header of a block: its icon, what it did and its measure.
fn header(
    model: &AppModel,
    run: &Run,
    block: &Block,
    place: &'static str,
    cx: &mut Context<AppModel>,
) -> gpui::Stateful<gpui::Div> {
    let state = &model.logs_v4;
    let open = state.is_open(block);
    let running = block.meta == "running" && run.live();
    let message = matches!(block.kind, Kind::Message | Kind::Answer);
    let command = block.kind == Kind::Command;
    let icon_ink = match block.level {
        Level::Info => match block.kind {
            Kind::Answer => theme::accent(),
            _ => theme::text_muted(),
        },
        level => level_ink(level),
    };
    let meta = if running {
        let since = data::elapsed((now_ms() - block.at).max(0));
        if command {
            format!("running · {since}")
        } else {
            "now".into()
        }
    } else {
        block.meta.clone()
    };
    let key = block.key;
    let title = if command {
        format!("$ {}", block.title)
    } else {
        block.title.clone()
    };
    let query = state.filters.query.clone();
    div()
        .id((place, key))
        .debug_selector(move || format!("{place}:{key}"))
        .w_full()
        .px(px(10.0))
        .py(px(6.0))
        .flex()
        .when(!message, |head| head.items_center())
        .when(message, |head| head.items_start())
        .gap(px(8.0))
        .rounded(px(8.0))
        .row_corners()
        .cursor_pointer()
        .tab_index(0)
        .hover(|s| s.bg(theme::surface_hover()))
        .focus_visible(|s| s.bg(theme::surface_hover()))
        .on_click(cx.listener(move |model, _, _, cx| model.toggle_log_block(key, cx)))
        .child(
            div()
                .flex_shrink_0()
                .size(px(22.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .when(!message, |b| b.bg(theme::surface_raised()))
                .child(if running {
                    state_mark(format!("logs-running-{key}"), StateMark::Running, px(14.0))
                } else {
                    icon(glyph_of(block.kind), px(14.0), icon_ink).into_any_element()
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .gap(px(6.0))
                .when(command, |title| {
                    title.font_family(theme::code_font()).text_size(px(12.0))
                })
                .when(!command, |title| title.text_size(px(12.5)))
                .when(message, |holder| {
                    holder
                        .whitespace_normal()
                        .text_size(px(13.0))
                        .line_height(px(19.0))
                        .when(block.kind == Kind::Answer, |holder| {
                            holder.text_color(theme::accent())
                        })
                        .child(crate::companion_list::marked(&title, &query))
                })
                .when(!message, |holder| {
                    holder
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(crate::companion_list::marked(&title, &query)),
                        )
                        .children(block.sub.clone().map(|sub| {
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.5))
                                .text_color(theme::text_subtle())
                                .child(sub)
                        }))
                }),
        )
        .children((!meta.is_empty()).then(|| {
            div()
                .flex_shrink_0()
                .font_family(theme::code_font())
                .text_size(px(11.0))
                .text_color(if running {
                    theme::running()
                } else {
                    theme::text_subtle()
                })
                .child(meta)
        }))
        .children(block.has_body().then(|| {
            icon(
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                px(13.0),
                theme::text_subtle(),
            )
        }))
}

/// One block, with the state the tape, the replay and the search give it.
fn block(
    model: &AppModel,
    run: &Run,
    index: usize,
    row: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.logs_v4;
    let Some(block) = run.blocks.get(index) else {
        return div().into_any_element();
    };
    let key = block.key;
    let open = state.is_open(block);
    let message = matches!(block.kind, Kind::Message | Kind::Answer);
    let selected = state.selected == Some(key);
    let hovered = state.hover == Some(Hover::Step(key));
    let future = state.cursor.is_some_and(|at| block.at > at);
    let current = state
        .cursor
        .is_some_and(|at| block.at <= at && at < block.at + run.span_of(block, now_ms()));
    let query = &state.filters.query;
    let dimmed = !query.is_empty() && !block.matches(query);
    let flash = state.flash.filter(|(of, _)| *of == key).map(|(_, at)| {
        let t = (Instant::now().saturating_duration_since(at).as_secs_f32()
            / super::FLASHES.as_secs_f32())
        .clamp(0.0, 1.0);
        1.0 - t
    });
    let (edge, ground, dashed) = match block.level {
        Level::Error => (
            theme::mix(theme::danger(), theme::border(), 0.55),
            theme::mix(theme::danger(), theme::surface(), 0.08),
            false,
        ),
        Level::Refused => (
            theme::mix(theme::needs(), theme::border(), 0.55),
            theme::mix(theme::needs(), theme::surface(), 0.08),
            false,
        ),
        Level::Quota => (
            theme::mix(theme::warning(), theme::border(), 0.5),
            theme::surface(),
            false,
        ),
        Level::Wait => (
            theme::mix(theme::needs(), theme::border(), 0.5),
            theme::surface(),
            true,
        ),
        _ => (theme::border(), theme::surface(), false),
    };
    let edge = if hovered && !selected {
        theme::accent()
    } else {
        edge
    };
    // A body opens and closes by growing, as tall as an estimate of its lines.
    let growing = state.toggled.filter(|(of, _)| *of == key).map(|(_, at)| {
        motion::ease_page(
            (Instant::now().saturating_duration_since(at).as_secs_f32()
                / super::OPENS.as_secs_f32())
            .clamp(0.0, 1.0),
        )
    });
    let body_shown = open || (growing.is_some() && block.has_body());
    let head = header(model, run, block, "logs-block", cx);
    let inner = body_shown.then(|| {
        let content = div()
            .pl(px(40.0))
            .pr(px(12.0))
            .pt(px(2.0))
            .pb(px(10.0))
            .text_size(px(12.5))
            .child(body(block, "logs-body", cx));
        match growing {
            Some(t) => {
                let t = if open { t } else { 1.0 - t };
                div()
                    .overflow_hidden()
                    .max_h(px(body_height(block) * t))
                    .opacity(t)
                    .child(content)
            }
            None => content,
        }
    });
    // The chosen one, wider when it was just reached, or the one the replay is on.
    let mark = if selected {
        Some((theme::accent(), 2.0 + flash.unwrap_or(0.0)))
    } else if let Some(strength) = flash {
        let ink = crate::pipelines_v4::thumb::faded(theme::accent(), strength);
        Some((ink, 3.0))
    } else {
        current.then(|| (theme::running(), 1.0))
    };
    let arrive = state
        .arrived
        .filter(|_| row < super::PATTERN_ROWS)
        .map(|since| {
            let after = since + super::ARRIVES_STEP * row as u32;
            motion::ease_page(
                (Instant::now()
                    .saturating_duration_since(after)
                    .as_secs_f32()
                    / super::ARRIVES.as_secs_f32())
                .clamp(0.0, 1.0),
            )
        });
    let card = div()
        .w_full()
        .rounded(px(8.0))
        .card_corners()
        .border_1()
        .border_color(if message && !selected && !hovered {
            gpui::transparent_black()
        } else {
            edge.into()
        })
        .when(dashed, |card| card.border_dashed())
        .when(!message, |card| card.bg(ground))
        .relative()
        .children(mark.map(|(color, width)| {
            ring(
                color,
                width,
                1.0,
                crate::appearance::geometry::card_radius(8.0),
            )
            .debug_selector(move || format!("logs-block-ring:{key}"))
        }))
        .when(future || dimmed, |card| {
            if crate::appearance::profiles::active().is_v4() {
                card.opacity(if future { 0.32 } else { 0.4 })
            } else {
                card.bg(theme::bg())
                    .border_color(theme::border())
                    .when(future, |card| card.border_dashed())
            }
        })
        .frame()
        .child(head)
        .children(inner);
    let t = arrive.unwrap_or(1.0);
    div()
        .w_full()
        .py(px(4.0))
        .opacity(t)
        .relative()
        .top(px(10.0 * (1.0 - t)))
        .child(card)
        .into_any_element()
}

fn turn_line(run: &Run, index: usize) -> AnyElement {
    let Some(turn) = run.turns.get(index) else {
        return div().into_any_element();
    };
    let lasted = (run.turn_end(turn, now_ms()) - turn.start).max(0);
    div()
        .w_full()
        .pt(px(12.0))
        .pb(px(4.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(11.5))
        .text_color(theme::text_subtle())
        .child(
            div()
                .font_weight(theme::strong())
                .text_color(theme::text_muted())
                .child(format!("Turn {}", turn.number)),
        )
        .child(duration(lasted))
        .child("·")
        .child(tokens(turn.tokens))
        .child(div().flex_1().h(px(1.0)).bg(theme::border()))
        .into_any_element()
}

/// The margins of the blocks. The rows carry them: a GPUI list only keeps its own above and
/// below, so the cards ran under the minimap and into the edges of the screen.
const LEFT: f32 = 12.0;
const MINIMAP_ROOM: f32 = 26.0;

fn row(
    model: &mut AppModel,
    index: usize,
    _window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    div()
        .w_full()
        .pl(px(LEFT))
        .pr(px(MINIMAP_ROOM))
        .child(row_content(model, index, cx))
        .into_any_element()
}

fn row_content(model: &mut AppModel, index: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let rows = Rc::clone(&state.rows);
    let Some(run) = state.run() else {
        return div().into_any_element();
    };
    match rows.get(index) {
        Some(RunRow::Turn(turn)) => turn_line(run, *turn),
        Some(RunRow::Block(block_at)) => block(model, run, *block_at, index, cx),
        _ => div()
            .py(px(40.0))
            .flex()
            .justify_center()
            .text_color(theme::text_muted())
            .child(if run.blocks.is_empty() {
                if run.live() {
                    "Nothing yet: the agent is starting.".to_owned()
                } else {
                    "Nothing was kept of this run.".to_owned()
                }
            } else {
                format!(
                    "Nothing with the filter “{}” in this run.",
                    model.logs_v4.only.words()
                )
            })
            .into_any_element(),
    }
}

/// The header of an open block stays on top while its body goes by.
fn stuck_header(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.logs_v4;
    let ListOffset {
        item_ix,
        offset_in_item,
    } = state.blocks_list.logical_scroll_top();
    if offset_in_item <= px(6.0) {
        return None;
    }
    let run = state.run()?;
    let RunRow::Block(index) = *state.rows.get(item_ix)? else {
        return None;
    };
    let block = run.blocks.get(index)?;
    if !state.is_open(block) || matches!(block.kind, Kind::Message | Kind::Answer) {
        return None;
    }
    Some(
        div()
            .absolute()
            .top_0()
            .left(px(LEFT))
            .right(px(MINIMAP_ROOM))
            .rounded(px(8.0))
            .card_corners()
            .border_1()
            .border_color(theme::border())
            .frame()
            .bg(theme::surface())
            .shadow(theme::card_shadow())
            .occlude()
            .child(header(model, run, block, "logs-stuck", cx))
            .into_any_element(),
    )
}

fn minimap(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let Some(run) = state.run() else {
        return div().into_any_element();
    };
    let rows = state
        .rows
        .iter()
        .map(|row| {
            let mark = match row {
                RunRow::Block(index) => run.blocks.get(*index).map(|block| {
                    let quiet = matches!(block.kind, Kind::Message | Kind::Answer);
                    (block.level, quiet, block.key)
                }),
                _ => None,
            };
            (row_height(model, run, *row), mark)
        })
        .collect();
    let picture = Rc::new(Minimap {
        rows,
        seen: seen_rows(model),
        selected: state.selected,
    });
    let bounds = state.mini_bounds.clone();
    let painted = Rc::clone(&picture);
    div()
        .id("logs-minimap")
        .debug_selector(|| "logs-minimap".into())
        .absolute()
        .right(px(6.0))
        .top(px(6.0))
        .bottom(px(6.0))
        .w(px(10.0))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                let area = model.logs_v4.mini_bounds.get();
                let fraction = f32::from(event.position.y - area.origin.y)
                    / f32::from(area.size.height).max(1.0);
                let row = picture.row_at(fraction);
                model.logs_v4.blocks_list.scroll_to(ListOffset {
                    item_ix: row.saturating_sub(picture.seen.1 / 2),
                    offset_in_item: px(0.0),
                });
                model.logs_v4.follow = false;
                model.logs_v4.scrolled = true;
                cx.notify();
            }),
        )
        .child(
            canvas(
                move |area, _, _| bounds.set(area),
                move |area, _, window, cx| painted.paint(area, window, cx),
            )
            .size_full(),
        )
        .into_any_element()
}

fn run_body(model: &mut AppModel, narrow: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let surfaced = state.surfaced.map_or(1.0, |at| {
        (Instant::now().saturating_duration_since(at).as_secs_f32() / super::FADES.as_secs_f32())
            .clamp(0.0, 1.0)
    });
    if surfaced < 1.0 {
        cx.notify();
    }
    let holder = div()
        .flex_1()
        .min_h_0()
        .relative()
        .mt(px(8.0))
        .opacity(surfaced);
    if narrow
        && state.full_output
        && let Some(big) = state.selected_block().and_then(|block| match &block.body {
            Body::Big(big) => Some(big),
            _ => None,
        })
    {
        let full = super::panel::full_output(big, state.full_scroll.clone(), cx);
        return holder
            .px(px(12.0))
            .pb(px(10.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(div().flex().child(pill(
                "logs-full-back",
                Icon::ChevronLeft,
                "Back to the blocks".into(),
                theme::border_strong(),
                cx,
                |model, _, cx| {
                    model.logs_v4.full_output = false;
                    cx.notify();
                },
            )))
            .child(div().flex_1().min_h_0().child(full))
            .into_any_element();
    }
    if state.surface == Surface::Terminal {
        return holder
            .divider(Side::Top)
            .child(super::term::view(model, cx))
            .into_any_element();
    }
    let app = cx.entity().downgrade();
    state.blocks_list.set_scroll_handler(move |event, _, cx| {
        let at_end = event.visible_range.end >= event.count;
        app.update(cx, |model, cx| model.logs_scrolled(at_end, cx))
            .ok();
    });
    let list = gpui::list(state.blocks_list.clone(), cx.processor(row))
        .size_full()
        .pt(px(4.0))
        .pb(px(40.0));
    let follow = {
        let live = state.run().is_some_and(Run::live);
        (live && !state.follow && state.cursor.is_none()).then(|| {
            div()
                .absolute()
                .bottom(px(14.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(pill(
                    "logs-jump",
                    Icon::ChevronDown,
                    "Jump to now".into(),
                    theme::mix(theme::running(), theme::border_strong(), 0.55),
                    cx,
                    |model, _, cx| model.go_live_log(cx),
                ))
        })
    };
    holder
        .child(list)
        .children(stuck_header(model, cx))
        .child(minimap(model, cx))
        .children(follow)
        .into_any_element()
}
