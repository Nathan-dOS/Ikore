//! The explorer (`R34`–`R36`): the events of every agent by hour, and under it the patterns that
//! put like events together, or the events one by one. The filters are in the panel.

use crate::appearance::geometry::{Side, Surface};
use std::rc::Rc;

use gpui::{
    AnyElement, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, SharedString,
    Window, canvas, div, prelude::*, px,
};

use super::data::{self, Level, Scope, Spot, grouped};
use super::tape::{self, Hours, level_ink};
use super::{Drag, ExRow, Hover, LogsV4, Mode};
use crate::app_model::AppModel;
use crate::companion_list::marked;
use crate::icons::Icon;
use crate::pipelines_v4::blocks::role_color;
use crate::pulsations_v4::history::{HOUR, Ms};
use crate::pulsations_v4::lanes::short_branch;
use crate::pulsations_v4::timeline::{between, clock, when};
use crate::theme;
use crate::widgets::{ButtonVariant, icon, segment_track, small_btn};

/// The colour of the square of an agent.
pub(crate) fn agent_ink(run: &data::Run) -> gpui::Rgba {
    let key = run
        .data
        .role
        .clone()
        .unwrap_or_else(|| run.data.agent_id.clone());
    role_color(&key.replace("_agent", ""))
}

/// The bar of a pattern and the dot of an event.
fn level_mark(level: Level) -> gpui::Rgba {
    match level {
        Level::Info => theme::border_strong(),
        other => level_ink(other),
    }
}

pub(crate) fn explorer(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    div()
        .id("logs-explorer")
        .debug_selector(|| "logs-explorer".into())
        .size_full()
        .min_h_0()
        .flex()
        .flex_col()
        .text_size(px(13.0))
        .line_height(px(18.0))
        .child(head(model, cx))
        .child(hours(model, cx))
        .child(if !state.loaded {
            waiting(if state.error.is_some() {
                "The logs could not be read."
            } else {
                "Reading the logs…"
            })
        } else if state.book.runs.is_empty() {
            waiting("No agent has run in this project yet. Run a pipeline and its log shows here.")
        } else {
            list(model, cx)
        })
        .into_any_element()
}

fn waiting(words: &'static str) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .px(px(14.0))
        .py(px(40.0))
        .flex()
        .justify_center()
        .text_color(theme::text_muted())
        .child(words)
        .into_any_element()
}

/// The count, what narrows it, and how it is grouped.
fn head(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let explorer = &state.explorer;
    let filters = &state.filters;
    let count = explorer.events.len();
    let problems = filters.scope == Scope::Problems;
    let noun = match (problems, count) {
        (true, 1) => "problem",
        (true, _) => "problems",
        (false, 1) => "event",
        (false, _) => "events",
    };
    let strong = |words: String| {
        div()
            .font_weight(theme::strong())
            .text_color(theme::text())
            .child(words)
    };
    let mut sentence = div()
        .flex_shrink_0()
        .flex()
        .gap(px(4.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted());
    // Nothing is counted before it is read.
    sentence = if state.loaded {
        sentence.child(strong(grouped(count as u64))).child(noun)
    } else {
        sentence.child("The last 7 days")
    };
    if state.loaded && state.mode == Mode::Patterns {
        let patterns = explorer.patterns.len();
        sentence = sentence
            .child("in")
            .child(strong(patterns.to_string()))
            .child(if patterns == 1 { "pattern" } else { "patterns" });
    }
    if state.loaded {
        sentence = sentence.child("· 7 days");
    }
    if state.book.truncated {
        // Said plainly: the week held more runs than one reading takes.
        sentence = sentence.child("· the newest runs only");
    }

    let now = super::nav::now_ms();
    let chip = |id: String, words: String| {
        div()
            .flex_shrink_0()
            .h(px(24.0))
            .pl(px(9.0))
            .pr(px(3.0))
            .rounded_full()
            .border_1()
            .border_color(theme::mix(theme::accent(), theme::surface(), 0.4))
            .bg(theme::accent_soft())
            .text_color(theme::accent())
            .text_size(px(12.0))
            .flex()
            .items_center()
            .gap(px(3.0))
            .child(words)
            .child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .size(px(18.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::mix(theme::accent(), theme::accent_soft(), 0.2)))
                    .child(icon(Icon::X, px(11.0), theme::accent())),
            )
            .into_any_element()
    };
    let mut chips = Vec::new();
    if let Some((from, to)) = filters.range {
        let words = between(from, to, now);
        chips.push(
            div()
                .id("logs-chip-range-target")
                .rounded_full()
                .tab_index(0)
                .focus_row(theme::surface_hover())
                .on_click(cx.listener(|model, _, _, cx| model.set_log_range(None, cx)))
                .child(chip("logs-chip-range".into(), words))
                .into_any_element(),
        );
    }
    for (index, (facet, value)) in filters.chosen.iter().enumerate() {
        let (facet, value) = (*facet, value.clone());
        let words = value.clone();
        chips.push(
            div()
                .id(("logs-chip", index))
                .rounded_full()
                .tab_index(0)
                .focus_row(theme::surface_hover())
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.toggle_log_facet(facet, &value, cx);
                }))
                .child(chip(format!("logs-chip:{index}"), words))
                .into_any_element(),
        );
    }

    let choice = |id: &'static str, words: &'static str, on: bool| {
        super::ringed(div().id(id).debug_selector(move || id.into()), on)
            .h(px(24.0))
            .flex()
            .items_center()
            .text_size(px(12.0))
            .child(words)
    };
    let scope = segment_track(div().flex_shrink_0())
        .p(px(2.0))
        .child(
            choice("logs-scope-problems", "Problems", problems)
                .on_click(cx.listener(|model, _, _, cx| model.set_log_scope(Scope::Problems, cx))),
        )
        .child(
            choice("logs-scope-all", "Everything", !problems).on_click(
                cx.listener(|model, _, _, cx| model.set_log_scope(Scope::Everything, cx)),
            ),
        );
    let mode = segment_track(div().flex_shrink_0())
        .p(px(2.0))
        .child(
            choice(
                "logs-mode-patterns",
                "Patterns",
                state.mode == Mode::Patterns,
            )
            .on_click(cx.listener(|model, _, _, cx| model.set_log_mode(Mode::Patterns, cx))),
        )
        .child(
            choice("logs-mode-events", "Events", state.mode == Mode::Events)
                .on_click(cx.listener(|model, _, _, cx| model.set_log_mode(Mode::Events, cx))),
        );
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .pt(px(10.0))
        .pb(px(6.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .child(sentence)
        .children(chips)
        .child(div().flex_1())
        .child(scope)
        .child(mode)
        .when_some(state.error.clone(), |head, error| {
            head.child(
                div()
                    .w_full()
                    .text_size(px(12.0))
                    .text_color(theme::danger())
                    .child(error),
            )
        })
        .into_any_element()
}

/// Where the histogram starts. Before the week is read it is the same week, still empty.
pub(crate) fn week_start(state: &LogsV4, now: Ms) -> Ms {
    if state.loaded {
        state.explorer.hours_from
    } else {
        now - data::WEEK
    }
}

/// The histogram of the week: dragging chooses a stretch, a double click clears it.
fn hours(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let now = super::nav::now_ms();
    let chosen = match state.drag {
        Some(Drag::Hours { from, to }) => Some((from.min(to), from.max(to))),
        _ => state.filters.range,
    };
    let picture = Hours {
        from: week_start(state, now),
        // The days are there while the week is read, so nothing moves when it arrives.
        buckets: if state.loaded {
            state.explorer.hours.clone()
        } else {
            vec![data::Bucket::default(); (data::WEEK / HOUR) as usize]
        },
        now,
        hovered: match state.hover {
            Some(Hover::Hour(hour)) => Some(hour),
            _ => None,
        },
        chosen,
    };
    let bounds = state.hours_bounds.clone();
    div()
        .id("logs-hours")
        .debug_selector(|| "logs-hours".into())
        .flex_shrink_0()
        .mx(px(14.0))
        .h(px(118.0))
        .cursor_crosshair()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, event: &MouseDownEvent, _, cx| {
                if event.click_count >= 2 {
                    model.logs_v4.drag = None;
                    model.set_log_range(None, cx);
                    return;
                }
                let at = model.hour_moment_at(event.position);
                model.logs_v4.drag = Some(Drag::Hours { from: at, to: at });
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(|model, event: &MouseMoveEvent, _, cx| {
            model.point_at_hours(event, cx);
        }))
        .on_hover(cx.listener(|model, inside: &bool, _, cx| {
            if !inside && model.logs_v4.drag.is_none() {
                model.logs_v4.hover = None;
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|model, _: &MouseUpEvent, _, cx| model.release_hours(cx)),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|model, _: &MouseUpEvent, _, cx| model.release_hours(cx)),
        )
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
    pub(crate) fn hour_moment_at(&self, position: gpui::Point<gpui::Pixels>) -> i64 {
        let area = self.logs_v4.hours_bounds.get();
        tape::hour_moment(
            f32::from(position.x - area.origin.x),
            f32::from(area.size.width),
            self.logs_v4.explorer.hours_from,
            super::nav::now_ms(),
        )
    }

    fn point_at_hours(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let at = self.hour_moment_at(event.position);
        if let Some(Drag::Hours { from, .. }) = self.logs_v4.drag {
            if event.pressed_button == Some(MouseButton::Left) {
                self.logs_v4.drag = Some(Drag::Hours { from, to: at });
                cx.notify();
            } else {
                self.release_hours(cx);
            }
            return;
        }
        let area = self.logs_v4.hours_bounds.get();
        let hour = tape::hour_at(
            f32::from(event.position.x - area.origin.x),
            f32::from(area.size.width),
            self.logs_v4.explorer.hours.len(),
        );
        self.logs_v4.pointer = event.position;
        if self.logs_v4.hover != Some(Hover::Hour(hour)) {
            self.logs_v4.hover = Some(Hover::Hour(hour));
            cx.notify();
        }
    }

    fn release_hours(&mut self, cx: &mut Context<Self>) {
        let Some(Drag::Hours { from, to }) = self.logs_v4.drag.take() else {
            return;
        };
        let (first, last) = (from.min(to), from.max(to));
        // A click chooses the hour it is on, when something happened in it.
        if last - first < HOUR / 3 {
            let start = self.logs_v4.explorer.hours_from;
            let index = ((first - start).max(0) / HOUR) as usize;
            let busy = self
                .logs_v4
                .explorer
                .hours
                .get(index)
                .is_some_and(|hour| hour.total() > 0);
            if busy {
                let from = start + index as i64 * HOUR;
                self.set_log_range(Some((from, from + HOUR)), cx);
            } else {
                cx.notify();
            }
            return;
        }
        self.set_log_range(Some((first, last)), cx);
    }
}

fn list(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .px(px(14.0))
        .child(
            gpui::list(model.logs_v4.explore_list.clone(), cx.processor(row))
                .flex_1()
                .pt(px(6.0))
                .pb(px(24.0)),
        )
        .into_any_element()
}

fn row(
    model: &mut AppModel,
    index: usize,
    _window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let explorer = Rc::clone(&model.logs_v4.explorer);
    let Some(row) = explorer.rows.get(index) else {
        return div().into_any_element();
    };
    // The rows of the open pattern carry its ground and its bar down to the last of them.
    let card = |child: AnyElement| {
        let level = model
            .logs_v4
            .open_pattern
            .as_ref()
            .and_then(|key| explorer.patterns.iter().find(|pattern| pattern.key == *key))
            .map_or(Level::Info, |pattern| pattern.level);
        let last = !matches!(
            explorer.rows.get(index + 1),
            Some(ExRow::Occurrence(_) | ExRow::MoreOccurrences(_))
        );
        inside(level, last, child)
    };
    match *row {
        ExRow::Pattern(at) => pattern_row(model, at, cx),
        ExRow::Occurrence(spot) => card(occurrence_row(model, spot, index, cx)),
        ExRow::MoreOccurrences(more) => card(
            div()
                .w_full()
                .pl(px(8.0))
                .py(px(4.0))
                .border_l_2()
                .border_color(theme::border_strong())
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(format!("and {more} more"))
                .into_any_element(),
        ),
        ExRow::Event(spot) => event_row(model, spot, index, cx),
        ExRow::ShowMore(more) => div()
            .py(px(12.0))
            .flex()
            .justify_center()
            .child(small_btn(
                "logs-show-more",
                format!("Show {} more", grouped(more.min(super::EVENT_ROWS) as u64)),
                ButtonVariant::Secondary,
                true,
                cx,
                |model, _, cx| model.show_more_log_events(cx),
            ))
            .into_any_element(),
        ExRow::Empty => empty(model),
    }
}

fn inside(level: Level, last: bool, child: AnyElement) -> AnyElement {
    div()
        .w_full()
        .relative()
        .pl(px(10.0))
        .pr(px(8.0))
        .bg(theme::surface_raised())
        .when(last, |row| {
            row.pb(px(8.0))
                .rounded_bl(px(6.0))
                .rounded_br(px(6.0))
                .divider(Side::Bottom)
        })
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom(px(if last { 9.0 } else { 0.0 }))
                .w(px(3.0))
                .bg(level_mark(level)),
        )
        .child(child)
        .into_any_element()
}

fn empty(model: &AppModel) -> AnyElement {
    let query = &model.logs_v4.filters.query;
    let mut words = if model.logs_v4.filters.is_clear() {
        "No problem in these 7 days. Everything shows the rest.".to_owned()
    } else {
        "Nothing with these filters.".to_owned()
    };
    if !query.is_empty() {
        words.push_str(&format!(" The search is for “{query}”."));
    }
    div()
        .py(px(40.0))
        .flex()
        .justify_center()
        .text_color(theme::text_muted())
        .child(words)
        .into_any_element()
}

/// Records where a row was drawn: opening it grows from there.
fn place(model: &AppModel, key: String) -> impl IntoElement {
    let places = model.logs_v4.places.clone();
    canvas(
        move |area, _, _| {
            places.borrow_mut().insert(key.clone(), area);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

fn square(run: &data::Run) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .size(px(7.0))
        .rounded(px(2.0))
        .bg(agent_ink(run))
}

/// A pattern: its count, what it says, who and where, its times and when it last happened.
fn pattern_row(model: &AppModel, at: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let Some(pattern) = state.explorer.patterns.get(at) else {
        return div().into_any_element();
    };
    let book = &state.book;
    let open = state.open_pattern.as_deref() == Some(pattern.key.as_str());
    let query = state.filters.query.clone();
    let now = super::nav::now_ms();
    let count = pattern.events.len();

    // The words of the template, with what changes between events in chips.
    let mut words: Vec<AnyElement> = Vec::new();
    let mut parts = pattern.template.split("{}").peekable();
    let mut slot = 0;
    while let Some(part) = parts.next() {
        // `: ` after a value belongs to it: no gap before the sign.
        let glued = slot > 0 && part.starts_with([':', ';', ',', '.', ')']);
        words.extend(part.split_whitespace().enumerate().map(|(index, word)| {
            div()
                .when(glued && index == 0, |sign| sign.ml(px(-4.0)))
                .child(marked(word, &query))
                .into_any_element()
        }));
        if parts.peek().is_some() {
            let (value, many) = pattern.value(slot);
            slot += 1;
            words.push(
                slot_chip(many)
                    .child(marked(&value, &query))
                    .into_any_element(),
            );
        }
    }

    let mut agents: Vec<AnyElement> = pattern
        .agents
        .iter()
        .take(4)
        .map(|name| {
            let ink = pattern
                .events
                .iter()
                .map(|spot| &book.runs[spot.run])
                .find(|run| run.data.agent == *name)
                .map_or_else(theme::text_muted, agent_ink);
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().size(px(7.0)).rounded(px(2.0)).bg(ink))
                .child(name.clone())
                .into_any_element()
        })
        .collect();
    if pattern.agents.len() > 4 {
        agents.push(
            div()
                .child(format!("+{}", pattern.agents.len() - 4))
                .into_any_element(),
        );
    }
    let branches = match pattern.branches.as_slice() {
        [] => None,
        [branch] => Some(format!("only on {}", short_branch(branch))),
        many => Some(format!("{} branches", many.len())),
    };
    let executions = data::counted(pattern.executions as u64, "execution", "executions");
    let last = pattern
        .events
        .first()
        .and_then(|spot| book.block(*spot))
        .map(|block| when(block.at, now))
        .unwrap_or_default();
    let marks: Vec<(i64, Level)> = pattern
        .events
        .iter()
        .filter_map(|spot| book.block(*spot).map(|block| (block.at, block.level)))
        .collect();
    let key = pattern.key.clone();
    let row_key = format!("pat:{key}");
    div()
        .id(("logs-pattern", at))
        .debug_selector(move || format!("logs-pattern:{at}"))
        .group("logs-row")
        .w_full()
        .relative()
        .rounded(px(6.0))
        .row_corners()
        .when(!open, |row| row.divider(Side::Bottom))
        .px(px(10.0))
        .py(px(9.0))
        .flex()
        .items_center()
        .gap(px(12.0))
        .cursor_pointer()
        .when(open, |row| {
            row.bg(theme::surface_raised())
                .rounded_bl(px(0.0))
                .rounded_br(px(0.0))
        })
        .tab_index(0)
        .hover(|row| row.bg(theme::surface_hover()))
        .focus_row(theme::surface_hover())
        .on_click(cx.listener(move |model, _, _, cx| model.toggle_log_pattern(&key, cx)))
        .child(place(model, row_key))
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(9.0))
                .bottom(px(if open { 0.0 } else { 9.0 }))
                .w(px(3.0))
                .rounded(px(2.0))
                .bg(level_mark(pattern.level)),
        )
        .child(
            div()
                .w(px(52.0))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_end()
                .child(
                    div()
                        .font_family(theme::code_font())
                        .text_size(px(15.0))
                        .font_weight(theme::strong())
                        .child(count.to_string()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(if count == 1 { "time" } else { "times" }),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(4.0))
                        .gap_y(px(2.0))
                        .line_height(px(19.5))
                        .children(words),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .children(agents)
                        .when_some(branches, |who, branches| who.child("·").child(branches))
                        .child("·")
                        .child(executions),
                ),
        )
        .child({
            let marks = Rc::new(marks);
            canvas(
                |_, _, _| {},
                move |area, _, window, cx| tape::paint_spark(&marks, now, area, window, cx),
            )
            .flex_shrink_0()
            .w(px(tape::SPARK.0))
            .h(px(tape::SPARK.1))
        })
        .child(
            div()
                .w(px(92.0))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .font_family(theme::code_font())
                .text_size(px(11.0))
                .text_color(theme::text_subtle())
                .child(last),
        )
        .into_any_element()
}

fn quiet_mono(width: f32, words: String) -> impl IntoElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .truncate()
        .font_family(theme::code_font())
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(words)
}

/// The words of an event and, quieter, its measure.
fn event_words(block: &data::Block, query: &str, quiet: bool) -> impl IntoElement {
    let meta = (!block.meta.is_empty()).then(|| format!("· {}", block.meta));
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .gap(px(5.0))
        .when(quiet, |words| words.text_color(theme::text_muted()))
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(marked(&block.title, query)),
        )
        .children(meta.map(|meta| {
            div()
                .flex_shrink_0()
                .text_color(theme::text_subtle())
                .child(meta)
        }))
}

fn occurrence_row(
    model: &AppModel,
    spot: Spot,
    index: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let book = &model.logs_v4.book;
    let (Some(run), Some(block)) = (book.runs.get(spot.run), book.block(spot)) else {
        return div().into_any_element();
    };
    let now = super::nav::now_ms();
    let row_key = format!("occ:{}:{}", run.data.id, block.key);
    let label = match &run.data.branch {
        Some(branch) => format!("{} · {}", run.label(), short_branch(branch)),
        None => run.label(),
    };
    let query = model.logs_v4.filters.query.clone();
    let grows = row_key.clone();
    div()
        .w_full()
        .child(
            div()
                .w_full()
                .pl(px(8.0))
                .border_l_2()
                .border_color(theme::border_strong())
                .child(
                    div()
                        .id(("logs-occurrence", index))
                        .debug_selector(move || format!("logs-occurrence:{index}"))
                        .w_full()
                        .relative()
                        .rounded(px(6.0))
                        .row_corners()
                        .px(px(8.0))
                        .py(px(5.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .text_size(px(12.5))
                        .cursor_pointer()
                        .tab_index(0)
                        .hover(|row| row.bg(theme::surface_hover()))
                        .focus_row(theme::surface_hover())
                        .on_click(cx.listener(move |model, _, _, cx| {
                            model.open_log_event(spot, grows.clone(), cx);
                        }))
                        .child(place(model, row_key))
                        .child(quiet_mono(time_width(96.0), when(block.at, now)))
                        .child(
                            div()
                                .w(px(84.0))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(square(run))
                                .child(div().truncate().child(run.data.agent.clone())),
                        )
                        .child(event_words(block, &query, true))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.5))
                                .text_color(theme::text_subtle())
                                .child(label),
                        ),
                ),
        )
        .into_any_element()
}

/// "yesterday 10:46" in the widest letters of the looks: a cut one loses its minutes.
fn time_width(before: f32) -> f32 {
    if crate::appearance::profiles::active().is_v4() {
        before
    } else {
        104.0
    }
}

fn event_row(model: &AppModel, spot: Spot, index: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let book = &model.logs_v4.book;
    let (Some(run), Some(block)) = (book.runs.get(spot.run), book.block(spot)) else {
        return div().into_any_element();
    };
    let now = super::nav::now_ms();
    let row_key = format!("ev:{}:{}", run.data.id, block.key);
    let grows = row_key.clone();
    let query = model.logs_v4.filters.query.clone();
    div()
        .id(("logs-event", index))
        .debug_selector(move || format!("logs-event:{index}"))
        .w_full()
        .relative()
        .divider(Side::Bottom)
        .px(px(8.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .tab_index(0)
        .hover(|row| row.bg(theme::surface_hover()))
        .focus_row(theme::surface_hover())
        .on_click(cx.listener(move |model, _, _, cx| {
            model.open_log_event(spot, grows.clone(), cx);
        }))
        .child(place(model, row_key))
        .child(quiet_mono(time_width(100.0), when(block.at, now)))
        .child(
            div()
                .flex_shrink_0()
                .size(px(8.0))
                .rounded_full()
                .bg(level_mark(block.level)),
        )
        .child(
            div()
                .w(px(84.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(square(run))
                .child(div().truncate().child(run.data.agent.clone())),
        )
        .child(event_words(block, &query, false))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(run.label()),
        )
        .into_any_element()
}

/// The words over the pointer on the histogram.
pub(crate) fn hour_tip(model: &AppModel, hour: usize) -> Option<(String, String)> {
    let explorer = &model.logs_v4.explorer;
    let bucket = explorer.hours.get(hour)?;
    let now = super::nav::now_ms();
    let from = explorer.hours_from + hour as i64 * HOUR;
    let title = format!(
        "{} · {}–{}",
        crate::pulsations_v4::timeline::day_name(from, now),
        clock(from),
        clock(from + HOUR)
    );
    let parts: Vec<String> = Level::ALL
        .into_iter()
        .rev()
        .filter(|level| bucket.counts[level.index()] > 0)
        .map(|level| {
            let count = u64::from(bucket.counts[level.index()]);
            let (one, many) = match level {
                Level::Error => ("error", "errors"),
                Level::Refused => ("refusal", "refusals"),
                Level::Quota => ("quota stop", "quota stops"),
                Level::Warn => ("warning", "warnings"),
                Level::Wait => ("wait", "waits"),
                Level::Info => ("other", "others"),
            };
            data::counted(count, one, many)
        })
        .collect();
    let body = if bucket.total() == 0 {
        "Nothing in this hour.".to_owned()
    } else {
        format!(
            "{}: {}",
            data::counted(u64::from(bucket.total()), "event", "events"),
            parts.join(", ")
        )
    };
    Some((title, body))
}

pub(crate) fn slot_chip(many: bool) -> gpui::Div {
    div()
        .px(px(5.0))
        .rounded(px(5.0))
        .control_corners()
        .border_1()
        .border_color(theme::border_strong())
        .when(many, |chip| chip.border_dashed())
        .bg(theme::surface())
        .font_family(theme::code_font())
        .text_size(px(12.0))
        .line_height(px(16.0))
}
