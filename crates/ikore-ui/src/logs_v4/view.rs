//! The screen: the explorer or a run, the row that grows into its run, and the words that follow
//! the pointer over the histogram and the tape.

use crate::appearance::geometry::Surface;
use std::time::Instant;

use gpui::{AnyElement, Context, KeyDownEvent, Window, canvas, div, prelude::*, px};

use super::{GROWS, Hover, REVEALS, SHRINKS};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::motion;
use crate::theme;
use crate::widgets::{icon, small_icon_button};

const TIP_WIDTH: f32 = 300.0;
const SEARCH_WIDTH: f32 = 304.0;
/// In a run the path says which one it is, and takes the room the search does not need.
const RUN_SEARCH_WIDTH: f32 = 208.0;

pub(crate) fn logs_screen(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    model.advance_logs(window, cx);
    if model.logs_v4.explorer_stale && model.logs_v4.open.is_none() {
        model.refresh_explorer();
    }
    let focus = model.logs_v4.focus.screen(cx);
    let state = &model.logs_v4;
    let now = Instant::now();
    // While a row grows the explorer is still underneath; once it covers the screen, the run is.
    let growing = state.zoom.filter(|zoom| !zoom.back).and_then(|zoom| {
        let passed = now.saturating_duration_since(zoom.since);
        (passed < GROWS).then(|| passed.as_secs_f32() / GROWS.as_secs_f32())
    });
    let explorer = state.open.is_none() || growing.is_some();
    let content = if explorer {
        let fade = growing.map_or(1.0, |t| 1.0 - (t / 0.65).clamp(0.0, 1.0));
        div()
            .size_full()
            .opacity(fade)
            .child(super::explore::explorer(model, cx))
            .into_any_element()
    } else {
        // Too narrow for the panel: what would open there opens in place of the blocks.
        let narrow = crate::context_rail::effective_collapsed(model, window, cx).1;
        super::run::run_view(model, narrow, cx)
    };
    let bounds = model.logs_v4.stage_bounds.clone();
    div()
        .id("logs-screen")
        .debug_selector(|| "logs-screen".into())
        .track_focus(&focus)
        .relative()
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .bg(theme::bg())
        .child(
            canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
        .child(content)
        .children(zoom_card(model))
        .children(tip(model))
        .into_any_element()
}

/// The card that grows from a row into the run, or folds back into it (`5.3`).
fn zoom_card(model: &AppModel) -> Option<AnyElement> {
    let zoom = model.logs_v4.zoom?;
    let stage = model.logs_v4.stage_bounds.get();
    if stage.size.width <= px(1.0) {
        return None;
    }
    let passed = Instant::now().saturating_duration_since(zoom.since);
    let length = if zoom.back { SHRINKS } else { GROWS };
    let t = motion::ease_page((passed.as_secs_f32() / length.as_secs_f32()).clamp(0.0, 1.0));
    let row = (zoom.from.origin - stage.origin, zoom.from.size);
    let full = (gpui::point(px(0.0), px(0.0)), stage.size);
    let (from, to) = if zoom.back { (full, row) } else { (row, full) };
    let mix = |a: gpui::Pixels, b: gpui::Pixels| a + (b - a) * t;
    let gone =
        (passed.saturating_sub(length).as_secs_f32() / REVEALS.as_secs_f32()).clamp(0.0, 1.0);
    Some(
        div()
            .debug_selector(|| "logs-zoom".into())
            .absolute()
            .left(mix(from.0.x, to.0.x))
            .top(mix(from.0.y, to.0.y))
            .w(mix(from.1.width, to.1.width))
            .h(mix(from.1.height, to.1.height))
            .rounded(px(8.0))
            .card_corners()
            .border_1()
            .border_color(theme::accent())
            .bg(theme::surface())
            .opacity((1.0 - gone) * if zoom.back { 0.9 } else { 1.0 })
            .into_any_element(),
    )
}

/// What the pointer is over on a picture.
fn tip(model: &AppModel) -> Option<AnyElement> {
    let state = &model.logs_v4;
    if state.drag.is_some() {
        return None;
    }
    let (title, body, hint) = match state.hover? {
        Hover::Hour(hour) if state.open.is_none() => {
            let (title, body) = super::explore::hour_tip(model, hour)?;
            (title, body, Some("Drag to choose a stretch."))
        }
        Hover::Step(key) if state.open.is_some() => {
            let block = state.block(key)?;
            let mut body = format!(
                "{} · {}",
                block.kind.track().words(),
                crate::pulsations_v4::timeline::clock_seconds(block.at)
            );
            let span = state
                .run()
                .map_or(block.span, |run| run.span_of(block, super::nav::now_ms()));
            if span > 0 {
                body.push_str(&format!(" · {}", super::data::elapsed(span)));
            }
            if !block.meta.is_empty() {
                body.push_str(&format!(" · {}", block.meta));
            }
            (block.title.clone(), body, None)
        }
        _ => return None,
    };
    let stage = state.stage_bounds.get();
    let x = f32::from(state.pointer.x - stage.origin.x);
    let y = f32::from(state.pointer.y - stage.origin.y);
    let (width, height) = (f32::from(stage.size.width), f32::from(stage.size.height));
    let left = if x + 16.0 + TIP_WIDTH > width - 8.0 {
        x - TIP_WIDTH - 14.0
    } else {
        x + 16.0
    };
    let top = if y + 90.0 > height - 8.0 {
        y - 80.0
    } else {
        y + 14.0
    };
    Some(
        div()
            .debug_selector(|| "logs-tip".into())
            .absolute()
            .left(px(left.max(6.0)))
            .top(px(top.max(6.0)))
            .w(px(TIP_WIDTH))
            .rounded(px(10.0))
            .card_corners()
            .border_1()
            .border_color(theme::border_strong())
            .control_edge(None)
            .bg(theme::surface())
            .shadow(theme::card_shadow())
            .px(px(11.0))
            .py(px(9.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .text_size(px(12.0))
            .child(
                div()
                    .truncate()
                    .text_size(px(13.0))
                    .font_weight(theme::strong())
                    .child(title),
            )
            .child(div().text_color(theme::text_muted()).child(body))
            .children(hint.map(|hint| {
                div()
                    .mt(px(4.0))
                    .text_size(px(11.5))
                    .text_color(theme::text_subtle())
                    .child(hint)
            }))
            .into_any_element(),
    )
}

/// Which branch the logs are of. It filters; your branch does not change (`N196`).
pub(crate) fn branch_filter(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let chosen = model.logs_v4.filters.branch.clone();
    let bounds = model.logs_v4.branch_anchor.clone();
    let (measured, keyed) = (bounds.clone(), bounds.clone());
    let ink = if chosen.is_some() {
        theme::accent()
    } else {
        theme::text_muted()
    };
    div()
        .id("logs-branch")
        .debug_selector(|| "logs-branch".into())
        .relative()
        .flex_shrink_0()
        .tab_index(0)
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(if chosen.is_some() {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.5))
        .text_color(ink)
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_hover()))
        .focus_visible(|style| style.border_color(theme::accent()))
        .tooltip(crate::widgets::text_tooltip(
            "Show only the logs of one branch. Your branch does not change.",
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
                    model.open_select("logs-branch", bounds.get(), window, cx);
                }
            }),
        )
        .on_key_down(cx.listener(move |model, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space" | "down") {
                model.open_select("logs-branch", keyed.get(), window, cx);
                cx.stop_propagation();
            }
        }))
        .into_any_element()
}

/// The search of the top line: the events of the explorer, or the blocks of the run.
pub(crate) fn search(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let Some(input) = state.search.clone() else {
        return div().into_any_element();
    };
    let written = !state.filters.query.is_empty();
    div()
        .id("logs-search")
        .debug_selector(|| "logs-search".into())
        .relative()
        .w(px(if state.open.is_some() {
            RUN_SEARCH_WIDTH
        } else {
            SEARCH_WIDTH
        }))
        .flex_shrink()
        .min_w(px(180.0))
        .capture_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
            match event.keystroke.key.as_str() {
                "escape" => {
                    model.clear_log_search(cx);
                    model.shell_focus.focus(window);
                }
                // In a run, `Enter` goes from one block with the words to the next.
                "enter" if model.logs_v4.open.is_some() => model.next_log_match(cx),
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
                        "logs-search-clear",
                        Icon::X,
                        "Clear the search",
                        true,
                        cx,
                        |model, _, cx| model.clear_log_search(cx),
                    )),
            )
        })
        .into_any_element()
}
