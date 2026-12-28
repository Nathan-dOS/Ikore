//! The screen: the stage where everything is drawn, and the controls that float over it. The
//! controls follow the sheets of the app (`sheet.rs`): hairlines, no box inside a box, and the
//! detail only with the pointer over it.

use std::time::Instant;

use gpui::{
    AnyElement, Context, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, SharedString, Window, canvas, div, prelude::*, px,
};

use ikore_core::persistence_service::RunLinkKind;

use super::grid::GridHit;
use super::history::{Cell, Ms, Pulse, State, agent_at, duration, tokens, worked};
use super::lanes::{self, short_branch};
use super::map::MapHit;
use super::nav::SEARCH_ROWS;
use super::pen::Pen;
use super::replay::{self, BAR_HEIGHT, Speed};
use super::timeline::{Preset, between, clock, clock_seconds, when};
use super::{Hover, Level, PulseView, sheet};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::appearance::profiles;
use crate::icons::Icon;
use crate::pipelines_v4::world::Point2;
use crate::theme;
use crate::widgets::{
    ButtonVariant, StateMark, icon, info_tip, small_btn, small_icon_button, state_mark,
    text_tooltip,
};

const TIP_WIDTH: f32 = 330.0;
const PREVIEW_WIDTH: f32 = 292.0;
/// Its line has the whole path to a run, so the field takes only what its words need.
const SEARCH_WIDTH: f32 = 186.0;
const REPLAY_HEIGHT: f32 = 58.0;

pub(crate) fn mark_of(state: State) -> StateMark {
    match state {
        State::NeedsYou => StateMark::NeedsYou,
        State::WaitingQuota => StateMark::WaitingQuota,
        State::Running | State::Asking => StateMark::Running,
        State::Queued => StateMark::Queued,
        State::Failed => StateMark::Failed,
        State::Cancelled => StateMark::Cancelled,
        State::Done => StateMark::Done,
        State::Idle => StateMark::Never,
    }
}

/// A state beside its words, in its colour.
pub(crate) fn state_chip_div(state: State) -> gpui::Div {
    let (ink, soft) = match state {
        State::NeedsYou => (theme::needs(), theme::needs_soft()),
        State::WaitingQuota => (theme::warning(), theme::warning_soft()),
        State::Running => (theme::running(), theme::running_soft()),
        State::Asking => (theme::purple(), theme::purple_soft()),
        State::Failed => (theme::danger(), theme::danger_soft()),
        State::Done => (theme::success(), theme::success_soft()),
        State::Queued | State::Cancelled | State::Idle => {
            (theme::text_muted(), theme::surface_raised())
        }
    };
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
        .child(state.words())
}

pub(crate) fn state_chip(state: State) -> AnyElement {
    state_chip_div(state).into_any_element()
}

/// The ground of what floats over the stage.
fn floats(bar: gpui::Div) -> gpui::Div {
    floats_with_radius(bar, 9.0)
}

fn floats_with_radius(bar: gpui::Div, v4_radius: f32) -> gpui::Div {
    let look = profiles::active();
    bar.rounded(px(v4_radius))
        .card_corners()
        .border_1()
        .border_color(if look.is_v4() {
            theme::border_strong()
        } else {
            look.sheet_edge()
        })
        .frame()
        .bg(if look.is_v4() {
            theme::mix(theme::surface(), theme::bg(), 0.95)
        } else {
            theme::surface()
        })
        .shadow(theme::card_shadow())
        .occlude()
}

pub(crate) fn pulsations_screen(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    model.advance_pulsations(window, cx);
    let at = Instant::now();
    let branch = model.active_branch_name(cx);
    let story = model.pulsations_v4.story();
    let frame = model.pulsations_v4.frame(at, branch);
    let focus = model.pulsations_v4.focus.screen(cx);
    let state = &model.pulsations_v4;
    let bounds = state.bounds.clone();
    let app = cx.entity().downgrade();
    let dragging = state.drag.is_some();
    let empty = state.pulses.runs.is_empty();
    let level = state.level.clone();
    let on_lanes = level == Level::Lanes;
    let points = matches!(state.hover, Some(Hover::Run(_) | Hover::Grid(_)))
        || matches!(
            state.hover,
            Some(Hover::Map(MapHit::Run(_) | MapHit::Agent { .. }))
        )
        || matches!(state.hover, Some(Hover::Trace(_) | Hover::Block(_)));
    let ruler = state.hover == Some(Hover::Ruler);

    div()
        .id("pulsations-panel")
        .debug_selector(|| "pulsations-panel".into())
        .track_focus(&focus)
        .relative()
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .bg(theme::bg())
        .child(
            div()
                .id("pulsations-stage")
                .debug_selector(|| "pulsations-stage".into())
                .absolute()
                .inset_0()
                .when(points && !dragging, |stage| stage.cursor_pointer())
                .when(ruler, |stage| stage.cursor_col_resize())
                .when(dragging && !ruler, |stage| stage.cursor_grabbing())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|model, event: &MouseDownEvent, window, _| {
                        model.shell_focus.focus(window);
                        model.press_on_pulses(event.position);
                    }),
                )
                .on_mouse_move(cx.listener(|model, event: &MouseMoveEvent, _, cx| {
                    if model.pulsations_v4.drag.is_none() {
                        model.point_at_pulses(event.position, cx);
                    } else if event.pressed_button == Some(MouseButton::Left) {
                        model.drag_pulses(event.position, cx);
                    } else {
                        model.release_pulses(event.position, cx);
                    }
                }))
                .on_hover(cx.listener(|model, inside: &bool, _, cx| {
                    if !inside {
                        model.leave_pulses(cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|model, event: &MouseUpEvent, _, cx| {
                        model.release_pulses(event.position, cx);
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|model, event: &MouseUpEvent, _, cx| {
                        model.release_pulses(event.position, cx);
                    }),
                )
                .on_scroll_wheel(cx.listener(|model, event, _, cx| model.scroll_pulses(event, cx)))
                .child(
                    canvas(
                        move |area, _, cx| {
                            if bounds.get() != area {
                                bounds.set(area);
                                cx.defer(move |cx| {
                                    app.update(cx, |_, cx| cx.notify()).ok();
                                });
                            }
                        },
                        move |area, _, window, cx| frame.paint(&mut Pen::new(window, cx, area)),
                    )
                    .absolute()
                    .inset_0(),
                ),
        )
        .children(names(model, cx))
        .when(!empty, |screen| {
            screen
                .children(top_bar(model, cx))
                .children(beside(model, cx))
                .when(on_lanes, |screen| screen.child(time_box(model, window, cx)))
        })
        .children(sheet::sheet(model, cx))
        .children(replay_bar(model, &story, at, window, cx))
        .children(tip(model))
        .children(chip(model, at))
        .when(empty, |screen| screen.child(nothing(model, cx)))
        .into_any_element()
}

/// What was clicked on another screen, on its way to its pulse (`N200`).
fn chip(model: &AppModel, at: Instant) -> Option<AnyElement> {
    let state = &model.pulsations_v4;
    let chip = state.chip.as_ref()?;
    let run = &state.pulses.runs[state.pulses.run_by_id(&chip.run)?];
    let to = state.lanes_layout().pulse_box(run, state.now())?;
    let part =
        at.saturating_duration_since(chip.since).as_secs_f32() / super::nav::CHIP.as_secs_f32();
    let eased = crate::motion::ease_in_out_cubic(part.clamp(0.0, 1.0));
    let [width, height] = state.size();
    let end = [to.x + to.w * 0.5, to.y - 18.0];
    let x = chip.from[0] + (end[0] - chip.from[0]) * eased;
    // It rises a little on the way, as something that was thrown.
    let arc = (eased * std::f32::consts::PI).sin() * 26.0;
    let y = chip.from[1] + (end[1] - chip.from[1]) * eased - arc;
    Some(
        div()
            .debug_selector(|| "pulse-chip".into())
            .absolute()
            .left(px((x - 70.0).clamp(6.0, (width - 146.0).max(6.0))))
            .top(px((y - 14.0).clamp(6.0, (height - 34.0).max(6.0))))
            .h(px(28.0))
            .px(px(12.0))
            .rounded_full()
            .border_1()
            .border_color(theme::running())
            .bg(theme::surface())
            .shadow(theme::floating_shadow())
            .opacity(1.0 - super::pen::ramp(0.86, 1.0, part))
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(12.5))
            .child(icon(Icon::Activity, px(13.0), theme::running()))
            .child(chip.label.clone())
            .into_any_element(),
    )
}

// ------------------------------------------------------------------ empty, loading, error

fn nothing(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pulsations_v4;
    let (title, text) = if model.open_project_id(cx).is_none() {
        (
            "Open a project to see what ran in it",
            "Every run of its pipelines shows here, on every branch.",
        )
    } else if state.error.is_some() {
        (
            "What ran could not be read",
            "The runs are safe. This screen only reads them.",
        )
    } else if model.pulses_loading() {
        ("Reading what ran…", "The last 30 days, on every branch.")
    } else {
        (
            "Nothing ran yet",
            "The first run of a pipeline draws its pulse here.",
        )
    };
    div()
        .id("pulsations-empty")
        .debug_selector(|| "pulsations-empty".into())
        .absolute()
        .inset_0()
        .bg(theme::bg())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.0))
        // As tall as its words, so what can be done stands right under them.
        .child(
            div()
                .flex_none()
                .child(crate::widgets::empty_panel(Icon::Activity, title, text)),
        )
        .when(
            state.error.is_none() && state.read.is_some() && !model.pulses_loading(),
            |panel| {
                panel.child(small_btn(
                    "pulsations-start",
                    "Start from tasks",
                    ButtonVariant::Primary,
                    true,
                    cx,
                    |model, _, cx| model.forge_action(crate::forge::ForgeAction::OpenBacklog, cx),
                ))
            },
        )
        .when_some(state.error.clone(), |panel, error| {
            panel
                .child(
                    div()
                        .max_w(px(420.0))
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(error),
                )
                .child(small_btn(
                    "pulsations-retry",
                    "Read again",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    |model, _, cx| model.refresh_pulse_history(cx),
                ))
        })
        .into_any_element()
}

// ------------------------------------------------------------------ the names of the lanes

fn names(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.pulsations_v4;
    if state.level != Level::Lanes || state.pulses.runs.is_empty() {
        return None;
    }
    // While the map leaves, the names come back with the lanes under it.
    let presence = state.turn.as_ref().map_or(1.0, |turn| {
        super::pen::ramp(0.4, 1.0, turn.part(Instant::now()))
    });
    let now = state.now();
    let layout = state.lanes_layout();
    let rows = layout.rows.iter().map(|row| {
        let lane = &state.pulses.lanes[row.lane];
        let open = state
            .pulses
            .runs_of_lane(row.lane)
            .filter(|run| run.data.end_ms.is_none())
            .map(|run| run.state_at(now))
            .min();
        let big = row.height >= 40.0;
        let agents = lane.agents.len();
        let mut about = match agents {
            0 => String::new(),
            1 => "1 agent".to_owned(),
            many => format!("{many} agents"),
        };
        if !lane.trigger.is_empty() {
            if !about.is_empty() {
                about.push_str(" · ");
            }
            about.push_str(&lane.trigger);
        }
        let selector = format!("pulse-lane:{}", lane.id);
        let group = SharedString::from(selector.clone());
        let id = lane.id.clone();
        let runs = state.pulses.runs_of_lane(row.lane).count();
        let failed = state
            .pulses
            .runs_of_lane(row.lane)
            .filter(|run| run.state() == State::Failed)
            .count();
        let count = match (runs, failed) {
            (1, 0) => "1 run".to_owned(),
            (runs, 0) => format!("{runs} runs"),
            (runs, failed) => format!("{runs} runs, {failed} failed"),
        };
        let v4 = profiles::active().is_v4();
        div()
            .id(group.clone())
            .debug_selector(move || selector.clone())
            .group(group.clone())
            .tab_index(0)
            .absolute()
            .left(px(5.0))
            .right(px(6.0))
            .top(px(row.top + 2.0))
            .h(px(row.height - 4.0))
            .pl(px(9.0))
            .pr(px(6.0))
            .rounded(px(7.0))
            .row_corners()
            .border_1()
            .border_color(gpui::transparent_black())
            .focus_visible(move |style| {
                if v4 {
                    style.border_color(theme::accent())
                } else {
                    style
                        .border_2()
                        .border_color(theme::accent())
                        .pl(px(8.0))
                        .pr(px(5.0))
                }
            })
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme::hover_bg()))
            .tooltip(text_tooltip(format!(
                "{}: {count} in 30 days. Click to compare the last ones side by side.",
                lane.name
            )))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.go_in_pulsations(Level::Grid(id.clone()), cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .line_height(px(17.0))
                            .font_weight(theme::strong())
                            .text_color(theme::text())
                            .child(lane.name.clone()),
                    )
                    .when(big && !about.is_empty(), |words| {
                        words.child(
                            div()
                                .truncate()
                                .text_size(px(11.0))
                                .line_height(px(15.0))
                                .text_color(theme::text_muted())
                                .child(about),
                        )
                    }),
            )
            .child(
                div()
                    .opacity(0.0)
                    .group_hover(group, |style| style.opacity(1.0))
                    .child(icon(Icon::Grid, px(13.0), theme::text_muted())),
            )
            .when_some(open, |row, open| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .size(px(7.0))
                        .rounded_full()
                        .bg(lanes::ink_of(open)),
                )
            })
    });
    Some(
        div()
            .id("pulse-lanes")
            .debug_selector(|| "pulse-lanes".into())
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(lanes::NAMES))
            .opacity(presence)
            .occlude()
            .bg(theme::surface())
            .divider(Side::Right)
            .child(
                div()
                    .h(px(lanes::RULER))
                    .pl(px(14.0))
                    .pr(px(8.0))
                    .divider(Side::Bottom)
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child("Pipelines")
                    .child(info_tip(
                        "pulse-lanes",
                        "Each run is a pulse: as wide as it took and as high as the agents that \
                         took part. A chain goes down from one lane to the next.",
                    )),
            )
            .children(rows)
            .into_any_element(),
    )
}

// ------------------------------------------------------------------ over the stage

fn back(
    id: &'static str,
    label: &'static str,
    target: Level,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let v4 = profiles::active().is_v4();
    floats(div())
        .h(px(30.0))
        .child(
            div()
                .id(id)
                .debug_selector(move || id.into())
                .tab_index(0)
                .h_full()
                .rounded(px(8.0))
                .control_corners()
                .when(v4, |btn| {
                    btn.pl(px(8.0))
                        .pr(px(12.0))
                        .focus_visible(|style| style.bg(theme::hover_bg()))
                })
                .when(!v4, |btn| {
                    btn.pl(px(7.0))
                        .pr(px(11.0))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .focus_visible(|style| {
                            style
                                .bg(theme::accent_soft())
                                .border_2()
                                .border_color(theme::accent())
                                .pl(px(6.0))
                                .pr(px(10.0))
                        })
                })
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(12.5))
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover_bg()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    if model.pulsations_v4.settled() {
                        model.go_in_pulsations(target.clone(), cx);
                    }
                }))
                .child(icon(Icon::ChevronLeft, px(13.0), theme::text_muted()))
                .child(label),
        )
        .into_any_element()
}

pub(crate) fn segment_frame(id: &'static str, selected: bool) -> gpui::Stateful<gpui::Div> {
    let v4 = profiles::active().is_v4();
    div()
        .id(id)
        .debug_selector(move || id.into())
        .tab_index(0)
        .h(px(24.0))
        .rounded(px(6.0))
        .control_corners()
        .when(v4, |segment| {
            segment
                .px(px(9.0))
                .focus_visible(|style| style.bg(theme::hover_bg()))
        })
        .when(!v4, |segment| {
            segment
                .px(px(8.0))
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(|style| {
                    style
                        .bg(theme::accent_soft())
                        .border_2()
                        .border_color(theme::accent())
                        .px(px(7.0))
                })
        })
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.0))
        .cursor_pointer()
        .text_color(if selected {
            theme::text()
        } else {
            theme::text_muted()
        })
        .when(selected, |segment| {
            segment
                .bg(if v4 {
                    theme::surface_hover()
                } else {
                    theme::accent_soft()
                })
                .font_weight(if v4 {
                    FontWeight::MEDIUM
                } else {
                    theme::strong()
                })
        })
        .hover(|style| style.text_color(theme::text()))
}

fn segment(
    id: &'static str,
    label: &'static str,
    glyph: Option<Icon>,
    selected: bool,
    cx: &mut Context<AppModel>,
    pick: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    segment_frame(id, selected)
        .on_click(cx.listener(move |model, _, _, cx| pick(model, cx)))
        .children(glyph.map(|glyph| {
            icon(
                glyph,
                px(13.0),
                if selected {
                    theme::text()
                } else {
                    theme::text_muted()
                },
            )
        }))
        .child(label)
        .into_any_element()
}

fn top_bar(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.pulsations_v4;
    let on_lanes = state.level == Level::Lanes;
    if !on_lanes && state.sheet_fills() {
        return None;
    }
    let mut bar = div()
        .absolute()
        .left(px(if on_lanes { lanes::NAMES + 12.0 } else { 12.0 }))
        .right(px(12.0))
        .top(px(if on_lanes { lanes::RULER + 26.0 } else { 10.0 }))
        .flex()
        .items_center()
        .gap(px(6.0));
    match &state.level {
        Level::Lanes => {}
        Level::Grid(_) => {
            // What the grid says begins where its columns do.
            let room = super::grid::NAMES - 12.0;
            bar = bar.child(div().min_w(px(room)).flex_shrink_0().flex().child(back(
                "pulsations-back",
                "Every pipeline",
                Level::Lanes,
                cx,
            )));
        }
        Level::Pulse(_) => {
            let view = state.pulse_view;
            bar = bar
                .child(back("pulsations-back", "Every pulsation", Level::Lanes, cx))
                .child(
                    floats(div())
                        .h(px(30.0))
                        .p(px(2.0))
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(segment(
                            "pulse-view-map",
                            "Map",
                            Some(Icon::Workflow),
                            view == PulseView::Map,
                            cx,
                            |model, cx| model.set_pulse_view(PulseView::Map, cx),
                        ))
                        .child(segment(
                            "pulse-view-trace",
                            "Trace",
                            Some(Icon::Trace),
                            view == PulseView::Trace,
                            cx,
                            |model, cx| model.set_pulse_view(PulseView::Trace, cx),
                        )),
                )
                .child(info_tip(
                    "pulse-view",
                    "Map shows where the pulse went. Trace shows how long each part took. The \
                     app remembers the one you prefer.",
                ));
            // Over the names of a trace the arrows would cover them: they go beside its buttons.
            if view == PulseView::Trace {
                let arrows: Vec<AnyElement> = [false, true]
                    .into_iter()
                    .filter_map(|forward| arrow(model, forward, px(28.0), px(28.0), cx))
                    .collect();
                if !arrows.is_empty() {
                    bar = bar.child(
                        floats(div())
                            .h(px(30.0))
                            .flex_shrink_0()
                            .flex()
                            .children(arrows),
                    );
                }
            }
        }
        Level::Inside(id) => {
            let root = state.root_of(id)?;
            let run = &state.pulses.runs[state.pulses.run_by_id(id)?];
            let count = state.pulses.pulses[run.pulse].runs.len();
            let mut place = match count {
                1 => String::new(),
                many => format!("{} of {many} in the chain", run.order),
            };
            if let Some(branch) = &run.data.branch {
                if !place.is_empty() {
                    place.push_str(" · ");
                }
                place.push_str(branch);
            }
            bar = bar
                .child(back(
                    "pulsations-back",
                    "The whole pulse",
                    Level::Pulse(root),
                    cx,
                ))
                .child(
                    div()
                        .h(px(30.0))
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(12.5))
                        .child(div().font_weight(theme::strong()).child(run.label()))
                        .child(div().text_color(theme::text_muted()).child(place)),
                );
        }
    }
    let banner = banner(model, cx);
    if on_lanes && banner.is_none() {
        return None;
    }
    let grid = matches!(state.level, Level::Grid(_));
    Some(
        bar.when(!grid, |bar| bar.child(div().flex_1()))
            .children(banner)
            .into_any_element(),
    )
}

/// What the level has to say on its own: the pattern of a grid, where the time of a pulse went
/// and what the filter hides.
fn banner(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.pulsations_v4;
    let now = state.now();
    // What matters the most never shrinks; the rest is cut with an ellipsis.
    let quiet = |text: String| {
        div()
            .min_w_0()
            .truncate()
            .text_color(theme::text_muted())
            .child(text)
    };
    let mut line = div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .whitespace_nowrap();
    let mut action: Option<gpui::Stateful<gpui::Div>> = None;
    match &state.level {
        Level::Lanes => {
            if state.filter.is_empty() {
                return None;
            }
            let lit = state.lit().iter().filter(|lit| **lit).count();
            let mut what: Vec<String> = Vec::new();
            what.extend(state.filter.branch.clone());
            what.extend(state.filter.states.iter().map(|state| state.words().into()));
            let query = state.filter.query.trim();
            if !query.is_empty() {
                what.push(format!("“{query}”"));
            }
            let count = if lit == 1 {
                "1 pulsation".to_owned()
            } else {
                format!("{lit} pulsations")
            };
            line = line
                .child(div().flex_shrink_0().child(what.join(", ")))
                .child(quiet(format!("{count}; the others are dimmed")));
            action = Some(small_btn(
                "pulsations-show-all",
                "Show all",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| model.clear_pulse_filter(cx),
            ));
        }
        Level::Grid(lane) => {
            let grid = state.grid_of(lane)?;
            match &grid.pattern {
                Some(pattern) => {
                    line = line.child(
                        div()
                            .flex_shrink_0()
                            .font_weight(theme::strong())
                            .text_color(theme::danger())
                            .child(format!(
                                "{} failed in {} of the last {}",
                                pattern.name, pattern.failed, pattern.of
                            )),
                    );
                    if let Some(branch) = pattern.branch.clone() {
                        let every = if pattern.failed > 1 { "all on" } else { "on" };
                        line = line.child(quiet(format!("{every} {}", short_branch(&branch))));
                        let only = state.grid_branch.as_ref() == Some(&branch);
                        let label = if only {
                            "Show every branch".to_owned()
                        } else {
                            format!("Only {}", short_branch(&branch))
                        };
                        action = Some(small_btn(
                            "pulse-grid-branch",
                            label,
                            ButtonVariant::Secondary,
                            true,
                            cx,
                            move |model, _, cx| {
                                let state = &mut model.pulsations_v4;
                                let only = state.grid_branch.as_ref() == Some(&branch);
                                state.grid_branch = (!only).then(|| branch.clone());
                                cx.notify();
                            },
                        ));
                    }
                }
                None => {
                    line = line.child(quiet(match grid.runs.len() {
                        0 | 1 => "Nothing to compare yet".into(),
                        many => format!("No failure in the last {many}"),
                    }));
                }
            }
        }
        Level::Pulse(_) if state.pulse_view == PulseView::Trace => {
            let pulse = &state.pulses.pulses[state.pulse()?];
            let spent = state.pulses.where_time_went(pulse, now);
            // The two that took the longest, each with its part of the pulse when there is room for
            // it. The panel has the rest, side by side.
            let wide = state.size()[0] >= 940.0;
            let whole = (pulse.end.unwrap_or(now) - pulse.start).max(1);
            let words = |part: &super::history::Spent| {
                let took = duration(part.time);
                if wide {
                    let share = part.time * 100 / whole;
                    format!("{} {took} ({share}%)", part.label)
                } else {
                    format!("{} {took}", part.label)
                }
            };
            let most = spent.iter().take(2).map(words).collect::<Vec<_>>();
            let (title, between) = if wide {
                ("Where the time went:", " · ")
            } else {
                ("Longest:", ", then ")
            };
            line = line
                .child(quiet(title.into()).flex_shrink_0())
                .child(div().min_w_0().truncate().child(most.join(between)));
        }
        _ => return None,
    }
    Some(
        floats(div())
            .debug_selector(|| "pulsations-banner".into())
            .min_w_0()
            .h(px(30.0))
            .pl(px(12.0))
            .pr(px(if action.is_some() { 4.0 } else { 12.0 }))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.5))
            .child(line)
            // Smaller than a button on its own: it is part of the line.
            .children(action.map(|action| action.flex_shrink_0().h(px(22.0))))
            .into_any_element(),
    )
}

/// The pulse, or the run, before and after the one on screen (`R31`).
fn beside(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.pulsations_v4;
    let inside = matches!(state.level, Level::Inside(_));
    if !(inside || matches!(state.level, Level::Pulse(_))) || state.sheet_fills() {
        return Vec::new();
    }
    if !inside && state.pulse_view == PulseView::Trace {
        return Vec::new();
    }
    let height = if inside {
        state.open_height() - 40.0
    } else {
        state.size()[1]
    };
    [false, true]
        .into_iter()
        .filter_map(|forward| {
            let arrow = floats(div()).child(arrow(model, forward, px(30.0), px(50.0), cx)?);
            let place = div().absolute().top(px(height * 0.5 - 26.0));
            let place = if forward {
                place.right(px(10.0))
            } else {
                place.left(px(10.0))
            };
            Some(place.child(arrow).into_any_element())
        })
        .collect()
}

/// One of the two arrows, when there is something on its side.
fn arrow(
    model: &AppModel,
    forward: bool,
    width: gpui::Pixels,
    height: gpui::Pixels,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let state = &model.pulsations_v4;
    let id = model.beside_in_pulsations(forward)?;
    let run = &state.pulses.runs[state.pulses.run_by_id(&id)?];
    let words = match (matches!(state.level, Level::Inside(_)), forward) {
        (true, true) => "Next in the chain",
        (true, false) => "Before in the chain",
        (false, true) => "Next pulsation",
        (false, false) => "Pulsation before",
    };
    let began = when(run.data.start_ms, state.now());
    let (selector, glyph) = if forward {
        ("pulse-next", Icon::ChevronRight)
    } else {
        ("pulse-before", Icon::ChevronLeft)
    };
    let v4 = profiles::active().is_v4();
    Some(
        div()
            .id(selector)
            .debug_selector(move || selector.into())
            .tab_index(0)
            .w(width)
            .h(height)
            .rounded(px(8.0))
            .control_corners()
            .when(!v4, |btn| {
                btn.border_1()
                    .border_color(gpui::transparent_black())
                    .focus_visible(|style| {
                        style
                            .bg(theme::accent_soft())
                            .border_2()
                            .border_color(theme::accent())
                    })
            })
            .when(v4, |btn| {
                btn.focus_visible(|style| style.bg(theme::hover_bg()))
            })
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|style| style.bg(theme::hover_bg()))
            .tooltip(text_tooltip(format!("{words}: {}, {began}", run.label())))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.go_beside_in_pulsations(forward, cx);
            }))
            .child(icon(glyph, px(16.0), theme::text_muted()))
            .into_any_element(),
    )
}

/// Room on the right of what stands at the foot of the stage: without the right panel the
/// Companion's button takes the corner.
pub(crate) fn corner(model: &AppModel, window: &Window, cx: &gpui::App) -> f32 {
    if crate::context_rail::effective_collapsed(model, window, cx).0 {
        144.0
    } else {
        10.0
    }
}

fn time_box(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pulsations_v4;
    let now = state.now();
    let goal = state.time.goal();
    let current = Preset::of(goal);
    let line = || div().w(px(1.0)).h(px(16.0)).mx(px(3.0)).bg(theme::border());
    floats(div())
        .debug_selector(|| "pulsations-time".into())
        .absolute()
        .right(px(corner(model, window, cx)))
        .bottom(px(10.0))
        .h(px(32.0))
        .p(px(3.0))
        .flex()
        .items_center()
        .gap(px(2.0))
        .child(small_icon_button(
            "pulsations-further",
            Icon::Minus,
            "Further away",
            true,
            cx,
            |model, _, cx| model.zoom_time(1.8, None, cx),
        ))
        .children(Preset::ALL.map(|preset| {
            let id = match preset {
                Preset::Week => "pulsations-week",
                Preset::Day => "pulsations-day",
                Preset::Hour => "pulsations-hour",
            };
            segment(
                id,
                preset.label(),
                None,
                preset == current,
                cx,
                move |model, cx| {
                    model.fly_to_preset(Some(preset), cx);
                },
            )
        }))
        .child(small_icon_button(
            "pulsations-closer",
            Icon::Plus,
            "Closer",
            true,
            cx,
            |model, _, cx| model.zoom_time(1.0 / 1.8, None, cx),
        ))
        .child(line())
        .child(segment(
            "pulsations-now",
            "Now",
            None,
            false,
            cx,
            |model, cx| {
                model.fly_to_preset(None, cx);
            },
        ))
        .child(line())
        .child(
            div()
                .px(px(7.0))
                .font_family(theme::code_font())
                .text_size(px(11.0))
                .text_color(theme::text_subtle())
                .child(between(goal.from as Ms, goal.to as Ms, now)),
        )
        .child(info_tip(
            "pulsations-time",
            "The wheel brings the time closer. Drag to move along it, or drag on the ruler to \
             choose a stretch.",
        ))
        .into_any_element()
}

// ------------------------------------------------------------------ the replay

fn replay_bar(
    model: &AppModel,
    story: &std::rc::Rc<Vec<super::history::Moment>>,
    at: Instant,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let state = &model.pulsations_v4;
    let inside = matches!(state.level, Level::Inside(_));
    if !(inside || matches!(state.level, Level::Pulse(_))) || state.sheet_fills() {
        return None;
    }
    let index = state.pulse()?;
    let pulse = state.pulses.pulses[index].clone();
    let now = state.now();
    let shown = state.replay.at(now);
    let (live, playing, speed) = (state.replay.live, state.replay.playing, state.replay.speed);
    let whole = pulse.end.unwrap_or(now) - pulse.start;
    let bounds = state.bar_bounds.clone();
    let width = f32::from(bounds.get().size.width).max(60.0);
    let (pulses, open, beat) = (state.pulses.clone(), state.inside(), state.beat(at));
    let pointer = state.bar_pointer;
    let told = story.clone();
    let painted = pulse.clone();
    let track = div()
        .id("replay-track")
        .debug_selector(|| "replay-track".into())
        .relative()
        .flex_1()
        .min_w(px(120.0))
        .h(px(BAR_HEIGHT))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, event: &MouseDownEvent, _, cx| {
                model.pulsations_v4.bar_held = true;
                model.point_at_replay(f32::from(event.position.x), cx);
            }),
        )
        .on_mouse_move(cx.listener(|model, event: &MouseMoveEvent, _, cx| {
            if event.pressed_button != Some(MouseButton::Left) {
                model.pulsations_v4.bar_held = false;
            }
            model.point_at_replay(f32::from(event.position.x), cx);
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|model, _: &MouseUpEvent, _, _| model.pulsations_v4.bar_held = false),
        )
        .on_hover(cx.listener(|model, inside: &bool, _, cx| {
            if !inside && !model.pulsations_v4.bar_held {
                model.pulsations_v4.bar_pointer = None;
                cx.notify();
            }
        }))
        .child(
            canvas(
                move |area, _, _| bounds.set(area),
                move |area, _, window, cx| {
                    let width = f32::from(area.size.width);
                    replay::paint_bar(
                        &mut Pen::new(window, cx, area),
                        width,
                        &replay::Bar {
                            pulses: &pulses,
                            pulse: &painted,
                            story: &told,
                            now,
                            at: shown,
                            open,
                            pointer,
                            beat,
                        },
                    );
                },
            )
            .absolute()
            .inset_0(),
        );
    let time = if live {
        (
            "live".to_owned(),
            format!("for {}", duration(now - pulse.start)),
        )
    } else {
        (
            clock_seconds(shown),
            format!("+{} of {}", duration(shown - pulse.start), duration(whole)),
        )
    };
    let (bottom, right) = if inside {
        (state.sheet_height() + 8.0, 10.0)
    } else {
        (10.0, corner(model, window, cx))
    };
    let preview = pointer.filter(|_| state.turn.is_none()).map(|x| {
        let moment = replay::bar_time(&pulse, now, width, x);
        let left = f32::from(state.bar_bounds.get().origin.x - state.bounds.get().origin.x);
        let place = (left + x - PREVIEW_WIDTH * 0.5)
            .clamp(8.0, (state.size()[0] - PREVIEW_WIDTH - 8.0).max(8.0));
        moment_preview(model, &pulse, story, moment, now)
            .absolute()
            .left(px(place))
            .bottom(px(bottom + REPLAY_HEIGHT + 8.0))
            .into_any_element()
    });
    Some(
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .child(
                floats_with_radius(div(), 12.0)
                    .id("pulse-replay")
                    .debug_selector(|| "pulse-replay".into())
                    .absolute()
                    .left(px(10.0))
                    .right(px(right))
                    .bottom(px(bottom))
                    .h(px(REPLAY_HEIGHT))
                    .pl(px(8.0))
                    .pr(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(small_icon_button(
                        "replay-play",
                        if playing { Icon::Pause } else { Icon::Play },
                        if playing {
                            "Pause"
                        } else {
                            "Play what happened. Nothing runs again."
                        },
                        true,
                        cx,
                        |model, _, cx| model.toggle_replay(cx),
                    ))
                    .child(small_icon_button(
                        "replay-before",
                        Icon::StepBack,
                        "The moment before",
                        true,
                        cx,
                        |model, _, cx| model.step_replay(false, cx),
                    ))
                    .child(small_icon_button(
                        "replay-after",
                        Icon::StepForward,
                        "The next moment",
                        true,
                        cx,
                        |model, _, cx| model.step_replay(true, cx),
                    ))
                    .child(track)
                    .child(
                        div()
                            .debug_selector(|| "replay-time".into())
                            .flex_shrink_0()
                            .min_w(px(136.0))
                            .flex()
                            .justify_end()
                            .gap(px(6.0))
                            .font_family(theme::code_font())
                            .text_size(px(11.0))
                            .text_color(theme::text_muted())
                            .child(div().text_color(theme::text()).child(time.0))
                            .child(time.1),
                    )
                    .child(
                        div()
                            .ml(px(4.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .children(Speed::ALL.map(|each| {
                                let id = match each {
                                    Speed::Slow => "replay-slow",
                                    Speed::Normal => "replay-normal",
                                    Speed::Fast => "replay-fast",
                                };
                                segment(id, each.label(), None, each == speed, cx, move |m, cx| {
                                    m.pulsations_v4.replay.speed = each;
                                    cx.notify();
                                })
                            })),
                    )
                    .when(pulse.end.is_none(), |bar| bar.child(live_button(live, cx)))
                    .child(info_tip(
                        "replay",
                        "The replay looks back at what happened, like turning the pages of a \
                         book. It starts no agent and calls no model.",
                    )),
            )
            .children(preview)
            .into_any_element(),
    )
}

fn live_button(live: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let v4 = profiles::active().is_v4();
    let ink = if live {
        theme::running()
    } else {
        theme::text_muted()
    };
    div()
        .id("replay-live")
        .debug_selector(|| "replay-live".into())
        .tab_index(0)
        .flex_shrink_0()
        .h(px(26.0))
        .rounded_full()
        .border_1()
        .border_color(if live {
            if v4 {
                theme::mix(theme::running(), theme::border(), 0.55)
            } else {
                theme::running()
            }
        } else {
            theme::border_strong()
        })
        .control_space(9.0, 0.0, theme::accent())
        .when(v4, |button| {
            button.focus_visible(|style| style.border_color(theme::accent()))
        })
        .when(live, |button| button.bg(theme::running_soft()))
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.0))
        .text_color(ink)
        .cursor_pointer()
        .hover(|style| style.border_color(theme::running()))
        .tooltip(text_tooltip("Back to what happens now"))
        .on_click(cx.listener(|model, _, _, cx| {
            model.pulsations_v4.replay.follow();
            cx.notify();
        }))
        .child(div().size(px(7.0)).rounded_full().bg(ink))
        .child("Live")
        .into_any_element()
}

/// What was going on at a moment: over the bar, and in the panel.
pub(crate) fn moment_lines(
    model: &AppModel,
    pulse: &Pulse,
    story: &[super::history::Moment],
    at: Ms,
    now: Ms,
) -> Vec<AnyElement> {
    let pulses = &model.pulsations_v4.pulses;
    let lines = pulses.lines_at(pulse, at);
    let line = |mark: Option<State>, text: String, quiet: bool| {
        div()
            .flex()
            .items_start()
            .gap(px(7.0))
            .child(
                div()
                    .w(px(13.0))
                    .pt(px(2.0))
                    .flex_shrink_0()
                    .children(mark.map(|state| {
                        state_mark(
                            format!("moment-{}", state.words()),
                            mark_of(state),
                            px(12.0),
                        )
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(quiet, |text| text.text_color(theme::text_muted()))
                    .child(text),
            )
            .into_any_element()
    };
    let mut told: Vec<AnyElement> = Vec::new();
    if lines.is_empty() {
        let ended = pulse.end.is_some_and(|end| at >= end - 200);
        let (state, text) = match pulse.state {
            State::Done if ended => (State::Done, "The pulsation ended well."),
            State::Failed if ended => (State::Failed, "The pulsation ended with a failure."),
            State::Cancelled if ended => (State::Cancelled, "You stopped the pulsation."),
            _ => (State::Idle, "Between one step and the next"),
        };
        told.push(line(Some(state), text.into(), false));
    }
    for (state, text) in lines {
        told.push(line(Some(state), text, false));
    }
    if let Some(last) = story.iter().rfind(|moment| moment.at <= at.min(now)) {
        told.push(line(
            None,
            format!("{} {}", clock(last.at), last.text),
            true,
        ));
    }
    told
}

fn moment_preview(
    model: &AppModel,
    pulse: &Pulse,
    story: &[super::history::Moment],
    at: Ms,
    now: Ms,
) -> gpui::Div {
    crate::sheet::look(div())
        .debug_selector(|| "replay-preview".into())
        .w(px(PREVIEW_WIDTH))
        .px(px(12.0))
        .py(px(9.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .text_size(px(12.0))
        .child(
            div()
                .font_family(theme::code_font())
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child(format!(
                    "{} · +{}",
                    clock_seconds(at),
                    duration(at - pulse.start)
                )),
        )
        .children(moment_lines(model, pulse, story, at, now))
}

impl AppModel {
    /// The pointer on the bar of the replay: it shows the moment, and takes the replay with it
    /// while the button is held.
    pub(crate) fn point_at_replay(&mut self, x: f32, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        let area = state.bar_bounds.get();
        let width = f32::from(area.size.width);
        let x = (x - f32::from(area.origin.x)).clamp(0.0, width);
        state.bar_pointer = Some(x);
        if state.bar_held
            && let Some(pulse) = state.pulse()
        {
            let at = replay::bar_time(&state.pulses.pulses[pulse], state.now(), width, x);
            self.seek_replay(at, cx);
        }
        cx.notify();
    }
}

// ------------------------------------------------------------------ the tip

/// What is under the pointer, said beside it.
fn tip(model: &AppModel) -> Option<AnyElement> {
    let state = &model.pulsations_v4;
    let hover = state.hover.as_ref().filter(|_| state.settled())?;
    let now = state.now();
    let at = state.replay.at(now);
    let pulses = &state.pulses;
    let mut mark = None;
    let title: String;
    let mut aside = None;
    let mut lines: Vec<(String, Option<gpui::Rgba>)> = Vec::new();
    let muted = Some(theme::text_muted());
    match hover {
        Hover::Ruler => return None,
        Hover::Run(index) => {
            let run = &pulses.runs[*index];
            let pulse = &pulses.pulses[run.pulse];
            mark = Some(pulse.state);
            title = pulses.pulse_label(pulse);
            aside = pulses.runs[pulse.root].data.title.clone();
            if pulse.root != *index {
                lines.push((
                    format!(
                        "You are on {}, {} of {} in the chain",
                        run.label(),
                        run.order,
                        pulse.runs.len()
                    ),
                    None,
                ));
            }
            let took = if pulse.end.is_none() {
                format!("going on for {}", duration(now - pulse.start))
            } else {
                duration(pulse.end.unwrap_or(now) - pulse.start)
            };
            let mut about = vec![when(pulse.start, now), took];
            about.extend(pulses.branch_of(pulse).map(str::to_owned));
            about.push(format!(
                "started by {}",
                pulses.runs[pulse.root].trigger_words()
            ));
            lines.push((about.join(" · "), muted));
            if pulse.runs.len() > 1 {
                // A question to one agent is not a step of the path.
                let asked = |run: &&usize| {
                    let origin = pulses.runs[**run].data.origin.as_ref();
                    origin.is_some_and(|origin| origin.kind == RunLinkKind::Consultation)
                };
                let path: Vec<&usize> = pulse.runs.iter().filter(|run| !asked(run)).collect();
                let mut chain: Vec<String> = path
                    .iter()
                    .take(4)
                    .map(|run| pulses.runs[**run].label())
                    .collect();
                if path.len() > 4 {
                    chain.push(format!("{} more", path.len() - 4));
                }
                if chain.len() > 1 {
                    lines.push((chain.join(" → "), None));
                }
            }
            let agents: usize = pulse
                .runs
                .iter()
                .map(|run| pulses.runs[*run].agents().count())
                .sum();
            let agents = match agents {
                1 => "1 agent".to_owned(),
                many => format!("{many} agents"),
            };
            lines.push((
                format!("{agents} · {}", tokens(pulses.tokens_of(pulse))),
                muted,
            ));
            for run in pulse.runs.iter().map(|run| &pulses.runs[*run]) {
                if let Some(error) = run
                    .data
                    .error
                    .as_ref()
                    .filter(|_| run.state() == State::Failed)
                {
                    lines.push((format!("{}: {error}", run.label()), Some(theme::danger())));
                }
                for agent in run.agents() {
                    let waiting = agent.waits.iter().find(|wait| wait.end_ms.is_none());
                    if let Some(wait) = waiting
                        && agent_at(agent, now) == State::NeedsYou
                    {
                        lines.push((
                            format!(
                                "{} waits for you since {}",
                                agent.name,
                                clock(wait.start_ms)
                            ),
                            Some(theme::needs()),
                        ));
                    }
                }
            }
        }
        Hover::Grid(GridHit::Run(index) | GridHit::Cell { run: index, .. }) => {
            let run = &pulses.runs[*index];
            mark = Some(if run.data.end_ms.is_none() {
                run.state_at(now)
            } else {
                run.state()
            });
            title = run.label();
            let mut about = vec![
                when(run.data.start_ms, now),
                duration(run.end_or(now) - run.data.start_ms),
            ];
            about.extend(run.data.branch.clone());
            lines.push((about.join(" · "), muted));
            if let Hover::Grid(GridHit::Cell { agent, .. }) = hover {
                let lane = pulses.lanes[run.lane].agents.iter();
                let name = lane
                    .filter(|(id, _)| id == agent)
                    .map(|(_, name)| name.clone())
                    .next()
                    .unwrap_or_else(|| agent.clone());
                let grid = state.grid_of(&pulses.lanes[run.lane].id)?;
                let column = grid.runs.iter().position(|known| known == index)?;
                let row = grid.rows.iter().find(|row| row.agent == *agent)?;
                match row.cells[column] {
                    Cell::Absent => lines.push((
                        format!("{name} is not in the pipeline of this branch"),
                        None,
                    )),
                    Cell::NotReached => lines.push((
                        format!("{name} did not get its turn: the run ended before"),
                        None,
                    )),
                    Cell::Ran { state, turns } => {
                        let took = run.agent(agent).map_or(0, |agent| worked(agent, now));
                        let again = if turns > 1 {
                            format!(" · {turns} turns")
                        } else {
                            String::new()
                        };
                        lines.push((
                            format!("{name}: {}{again} · {}", state.words(), duration(took)),
                            None,
                        ));
                        if let Some(said) = run.agent(agent).and_then(|a| a.summary.clone()) {
                            lines.push((said, muted));
                        }
                    }
                }
            }
        }
        Hover::Map(MapHit::Other(tile)) => {
            title = state.map.tiles.get(*tile)?.title.clone();
            lines.push(("It took no part in this pulsation".into(), muted));
        }
        Hover::Map(MapHit::Run(index)) => {
            let run = &pulses.runs[*index];
            let shown = run.state_at(at);
            mark = Some(shown);
            title = run.label();
            aside.clone_from(&run.data.title);
            let from = run
                .parent
                .map(|parent| format!("started by {}", pulses.runs[parent].label()))
                .unwrap_or_else(|| format!("started by {}", run.trigger_words()));
            lines.push((from, muted));
            lines.push((
                if shown == State::Idle {
                    "It had not begun at this moment of the replay".into()
                } else {
                    format!(
                        "{} · {} · {}",
                        clock(run.data.start_ms),
                        duration(run.end_or(now) - run.data.start_ms),
                        tokens(run.tokens())
                    )
                },
                muted,
            ));
        }
        Hover::Map(MapHit::Agent { run, agent }) => {
            let run = &pulses.runs[*run];
            return agent_tip(model, run, agent, at, now);
        }
        Hover::Block(block) => {
            let run = &pulses.runs[state.inside()?];
            return agent_tip(model, run, block, at, now);
        }
        Hover::Trace(row) => {
            let run = &pulses.runs[row.run];
            if let Some(agent) = row.agent {
                let agent = run.data.agents[agent].agent_id.clone();
                return agent_tip(model, run, &agent, at, now);
            }
            mark = Some(run.state_at(at));
            title = run.label();
            aside.clone_from(&run.data.title);
            lines.push((
                format!(
                    "{} · {} · {}",
                    clock(run.data.start_ms),
                    duration(run.end_or(now) - run.data.start_ms),
                    tokens(run.tokens())
                ),
                muted,
            ));
        }
    }
    Some(tip_at(model, mark, title, aside, lines))
}

fn agent_tip(
    model: &AppModel,
    run: &super::history::Run,
    id: &str,
    at: Ms,
    now: Ms,
) -> Option<AnyElement> {
    let Some(agent) = run.agent(id) else {
        let drawing = model.pulsations_v4.drawings.get(&run.data.id);
        let name = drawing
            .and_then(|drawing| drawing.blocks.iter().find(|block| block.id == id))
            .map(|block| block.name.clone())
            .or_else(|| {
                let tiles = &model.pulsations_v4.map.tiles;
                let tile = tiles.iter().find(|tile| tile.id == run.data.pipeline_id)?;
                let nodes = &tile.view.graph.nodes;
                let index = nodes.iter().position(|node| node.id == id)?;
                tile.names.get(index).cloned()
            })
            .unwrap_or_else(|| id.to_owned());
        let lines = vec![(
            "It has not had its turn in this run".to_owned(),
            Some(theme::text_muted()),
        )];
        return Some(tip_at(model, Some(State::Idle), name, None, lines));
    };
    let state = agent_at(agent, at);
    let mut lines = Vec::new();
    let mut about = vec![state.words().to_owned()];
    if state != State::Idle {
        about.push(duration(worked(agent, now)));
        if !agent.action {
            about.push(tokens(agent.tokens));
        }
    }
    lines.push((about.join(" · "), Some(theme::text_muted())));
    if state != State::Idle {
        if let Some(error) = agent.error.as_ref().filter(|_| state == State::Failed) {
            lines.push((error.clone(), Some(theme::danger())));
        } else if let Some(said) = &agent.summary {
            lines.push((said.clone(), None));
        }
        if !agent.artifacts.is_empty() {
            lines.push((
                format!("Handed on {}", agent.artifacts.join(", ")),
                Some(theme::text_muted()),
            ));
        }
    }
    let aside = agent
        .model
        .clone()
        .map(|model| format!("{} · {model}", crate::pipelines_v4::blocks::readable_id(id)));
    Some(tip_at(model, Some(state), agent.name.clone(), aside, lines))
}

fn tip_at(
    model: &AppModel,
    mark: Option<State>,
    title: String,
    aside: Option<String>,
    lines: Vec<(String, Option<gpui::Rgba>)>,
) -> AnyElement {
    let state = &model.pulsations_v4;
    let [width, height] = state.size();
    let [x, y]: Point2 = state.pointer;
    let right = x + 18.0 + TIP_WIDTH < width;
    let below = y < height * 0.58;
    let tip = crate::sheet::look(div())
        .debug_selector(|| "pulse-tip".into())
        .max_w(px(TIP_WIDTH))
        .px(px(12.0))
        .py(px(9.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .text_size(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .children(mark.map(|state| state_mark("pulse-tip-mark", mark_of(state), px(13.0))))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(13.0))
                        .font_weight(theme::strong())
                        .child(title),
                )
                .when_some(aside, |row, aside| {
                    row.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text_subtle())
                            .child(aside),
                    )
                }),
        )
        .children(lines.into_iter().map(|(text, color)| {
            div()
                .when_some(color, |line, color| line.text_color(theme::words(color)))
                .child(text)
        }));
    let place = div().absolute().w(px(TIP_WIDTH)).flex();
    let place = if right {
        place.left(px(x + 18.0)).justify_start()
    } else {
        place
            .left(px((x - 14.0 - TIP_WIDTH).max(6.0)))
            .justify_end()
    };
    let place = if below {
        place.top(px(y + 16.0))
    } else {
        place.bottom(px(height - y + 12.0))
    };
    place.child(tip).into_any_element()
}

// ------------------------------------------------------------------ the top line

/// Where the screen is, after its name in the top line of the shell.
pub(crate) fn place_words(model: &AppModel) -> Vec<(String, Option<Level>)> {
    let state = &model.pulsations_v4;
    let pulses = &state.pulses;
    match &state.level {
        Level::Lanes => Vec::new(),
        Level::Grid(lane) => {
            let name = pulses.lane_by_id(lane).map(|lane| &pulses.lanes[lane].name);
            vec![(
                format!(
                    "Last runs of {}",
                    name.map_or(lane.as_str(), String::as_str)
                ),
                None,
            )]
        }
        Level::Pulse(id) => pulses
            .run_by_id(id)
            .map(|run| (pulses.pulse_label(pulses.pulse_of(run)), None))
            .into_iter()
            .collect(),
        Level::Inside(id) => {
            let Some(run) = pulses.run_by_id(id) else {
                return Vec::new();
            };
            let pulse = pulses.pulse_of(run);
            let root = pulses.runs[pulse.root].data.id.clone();
            let mut words = vec![(pulses.pulse_label(pulse), Some(Level::Pulse(root)))];
            let inside = if pulse.root == run {
                "inside".to_owned()
            } else {
                pulses.runs[run].label()
            };
            words.push((inside, None));
            words
        }
    }
}

/// Which branches the lanes show (`N196`): it filters, and never changes the checkout.
pub(crate) fn branch_filter(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let chosen = model.pulsations_v4.filter.branch.clone();
    let bounds = model.pulsations_v4.branch_anchor.clone();
    let (measured, keyed) = (bounds.clone(), bounds.clone());
    let ink = if chosen.is_some() {
        theme::accent()
    } else {
        theme::text_muted()
    };
    let v4 = profiles::active().is_v4();
    div()
        .id("pulsations-branch")
        .debug_selector(|| "pulsations-branch".into())
        .relative()
        .flex_shrink_0()
        .tab_index(0)
        .h(px(24.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(if chosen.is_some() {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .control_space(8.0, 0.0, theme::accent())
        .when(v4, |button| {
            button.focus_visible(|style| style.border_color(theme::accent()))
        })
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.5))
        .text_color(ink)
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_hover()))
        .tooltip(text_tooltip(
            "See what ran on each branch. Your branch does not change.",
        ))
        .child(
            canvas(move |area, _, _| measured.set(area), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(icon(Icon::GitBranch, px(12.0), ink))
        .child(
            div()
                .max_w(px(180.0))
                .truncate()
                .child(chosen.unwrap_or_else(|| "Every branch".into())),
        )
        .child(icon(Icon::ChevronDown, px(11.0), ink))
        .on_click(
            cx.listener(move |model, event: &gpui::ClickEvent, window, cx| {
                if !crate::select_menu::released_key(event) {
                    model.open_select("pulsations-branch", bounds.get(), window, cx);
                }
            }),
        )
        .on_key_down(cx.listener(move |model, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space" | "down") {
                model.open_select("pulsations-branch", keyed.get(), window, cx);
                cx.stop_propagation();
            }
        }))
        .into_any_element()
}

/// The search of the top line, with what it found under it.
pub(crate) fn search(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pulsations_v4;
    let Some(input) = state.search.clone() else {
        return div().into_any_element();
    };
    let written = !state.filter.query.is_empty();
    let found = state.search_open.then(|| results(model, cx));
    div()
        .id("pulsations-search")
        .debug_selector(|| "pulsations-search".into())
        .relative()
        .w(px(SEARCH_WIDTH))
        .flex_shrink_0()
        .capture_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
            let state = &mut model.pulsations_v4;
            match event.keystroke.key.as_str() {
                "escape" => {
                    model.clear_pulse_search(cx);
                    model.shell_focus.focus(window);
                }
                "enter" if state.search_open => {
                    let pick = state.search_pick;
                    model.pick_pulse_result(pick, cx);
                    model.shell_focus.focus(window);
                }
                "down" | "up" if state.search_open => {
                    let down = event.keystroke.key == "down";
                    let count = model.pulse_results().len().min(SEARCH_ROWS);
                    if count > 0 {
                        let pick = &mut model.pulsations_v4.search_pick;
                        *pick = (*pick + if down { 1 } else { count - 1 }) % count;
                    }
                }
                _ => return,
            }
            cx.notify();
            cx.stop_propagation();
        }))
        .child(input)
        .child(div().absolute().left(px(9.0)).top(px(8.0)).child(icon(
            Icon::Search,
            px(13.0),
            theme::text_subtle(),
        )))
        .when(written, |field| {
            field.child(
                div()
                    .absolute()
                    .right(px(3.0))
                    .top(px(2.0))
                    .child(small_icon_button(
                        "pulsations-search-clear",
                        Icon::X,
                        "Clear the search",
                        true,
                        cx,
                        |model, _, cx| model.clear_pulse_search(cx),
                    )),
            )
        })
        .children(found)
        .into_any_element()
}

fn results(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pulsations_v4;
    let now = state.now();
    let found = model.pulse_results();
    let foot = match found.len() {
        0 => format!("Nothing with “{}”", state.filter.query.trim()),
        1 => "1 pulsation; the others are dimmed on the lanes".into(),
        many => format!("{many} pulsations; the others are dimmed on the lanes"),
    };
    let rows: Vec<AnyElement> = found
        .iter()
        .take(SEARCH_ROWS)
        .enumerate()
        .map(|(index, (pulse, why))| {
            let pulse = &state.pulses.pulses[*pulse];
            let label = state.pulses.pulse_label(pulse);
            let selector = format!("pulsations-found:{index}");
            let v4 = profiles::active().is_v4();
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .h(px(32.0))
                .px(px(12.0))
                .row_corners()
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .when(index == state.search_pick, |row| {
                    row.bg(if v4 {
                        theme::hover_bg()
                    } else {
                        theme::accent_soft()
                    })
                })
                .hover(|style| style.bg(theme::hover_bg()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |model, _, window, cx| {
                        cx.stop_propagation();
                        model.pick_pulse_result(index, cx);
                        model.shell_focus.focus(window);
                    }),
                )
                .child(state_mark(
                    format!("pulsations-found-{index}"),
                    mark_of(pulse.state),
                    px(12.0),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .flex()
                        .gap(px(6.0))
                        .child(div().flex_shrink_0().child(label.clone()))
                        .when(*why != label, |row| {
                            row.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme::text_subtle())
                                    .child(why.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(theme::code_font())
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(when(pulse.start, now)),
                )
                .into_any_element()
        })
        .collect();
    gpui::deferred(
        crate::sheet::look(div())
            .debug_selector(|| "pulsations-results".into())
            .absolute()
            .top(px(34.0))
            .right_0()
            .w(px(380.0))
            .py(px(6.0))
            .occlude()
            .text_size(px(12.5))
            .children(rows)
            .child(
                div()
                    .px(px(12.0))
                    .py(px(5.0))
                    .text_size(px(11.5))
                    .text_color(theme::text_subtle())
                    .child(foot),
            ),
    )
    .with_priority(2)
    .into_any_element()
}

#[cfg(test)]
mod appearance_tests {
    use gpui::{Refineable, Style, Styled};

    use super::*;
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::theme::{ThemeMode, ThemeTestGuard};

    fn style(mut view: impl Styled) -> Style {
        let mut style = Style::default();
        style.refine(view.style());
        style
    }

    #[test]
    fn pulsations_floating_bars_follow_profile_card_corners_and_surface() {
        let _guard = ThemeTestGuard::new();
        for profile in &PROFILES {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                let look = Look { profile, mode };
                profiles::set_active(look);
                let s = style(floats(div()));
                assert_eq!(
                    s.corner_radii.top_left,
                    px(profile.shape.card_radius).into(),
                    "{}: floats must follow profile card_radius",
                    look.label()
                );
                assert_eq!(
                    s.background,
                    Some(gpui::Fill::Color(theme::surface().into())),
                    "{}: floats must use opaque profile surface",
                    look.label()
                );
                assert_eq!(
                    s.border_color,
                    Some(look.sheet_edge().into()),
                    "{}: floats must use profile sheet_edge",
                    look.label()
                );
            }
        }
    }
}
