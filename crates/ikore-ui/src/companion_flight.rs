//! The move of a conversation between the tab and the floating chat (`QC6`): the reading column
//! shrinks into the window, or the window grows into the column, drawn over everything for a
//! moment. It takes no input, so the surface it lands on is already usable underneath.

use std::time::{Duration, Instant};

use gpui::{AnyElement, Bounds, IntoElement, Pixels, Window, div, point, prelude::*, px, size};

use crate::app_model::AppModel;
use crate::motion::{ease_page, reduced_motion};
use crate::theme;

/// The window grows into the column.
pub(crate) const INTO_TAB: Duration = Duration::from_millis(560);
/// The column shrinks into the window.
pub(crate) const INTO_FLOAT: Duration = Duration::from_millis(520);
/// The same from a piece of evidence, which also goes somewhere.
pub(crate) const INTO_FLOAT_FROM_EVIDENCE: Duration = Duration::from_millis(420);

/// The part of the crossing where the drawing gives way to the surface under it.
const HANDS_OVER: f32 = 0.7;

pub(crate) struct Flight {
    title: String,
    into_float: bool,
    started: Instant,
    duration: Duration,
}

impl AppModel {
    pub(crate) fn start_companion_flight(
        &mut self,
        id: &str,
        into_float: bool,
        duration: Duration,
        cx: &gpui::App,
    ) {
        self.companion.flight = (!reduced_motion()).then(|| Flight {
            title: self.companion_title(id, cx).unwrap_or_default(),
            into_float,
            started: Instant::now(),
            duration,
        });
    }
}

/// The crossing on its way, or nothing.
pub(crate) fn overlay(model: &AppModel, window: &mut Window) -> Option<AnyElement> {
    let flight = model.companion.flight.as_ref()?;
    let progress = flight.started.elapsed().as_secs_f32() / flight.duration.as_secs_f32();
    if progress >= 1.0 || reduced_motion() {
        return None;
    }
    window.request_animation_frame();

    let viewport = window.viewport_size();
    let view = (f32::from(viewport.width), f32::from(viewport.height));
    let frame = crate::companion_dock::clamped(model.companion_dock.frame, view);
    let float = Bounds {
        origin: point(
            px(view.0 - frame.right as f32 - frame.width as f32),
            px(view.1 - frame.bottom as f32 - frame.height as f32),
        ),
        size: size(px(frame.width as f32), px(frame.height as f32)),
    };
    // Where the reading column was last drawn; before the tab was ever seen, the middle.
    let column = model.companion.reading_bounds.get().unwrap_or(Bounds {
        origin: point(px(view.0 * 0.28), px(48.0)),
        size: size(px(view.0 * 0.5), px((view.1 - 80.0).max(200.0))),
    });
    let (from, to) = if flight.into_float {
        (column, float)
    } else {
        (float, column)
    };
    let eased = ease_page(progress);
    let between = |a: Pixels, b: Pixels| a + (b - a) * eased;
    // The window is rounded and the column is not.
    let rounding = if flight.into_float {
        eased
    } else {
        1.0 - eased
    };
    let opacity = if progress < HANDS_OVER {
        1.0
    } else {
        1.0 - (progress - HANDS_OVER) / (1.0 - HANDS_OVER)
    };
    Some(
        div()
            .debug_selector(|| "companion-flight".into())
            .absolute()
            .left(between(from.origin.x, to.origin.x))
            .top(between(from.origin.y, to.origin.y))
            .w(between(from.size.width, to.size.width))
            .h(between(from.size.height, to.size.height))
            .rounded(px(crate::appearance::geometry::card_radius(12.0) * rounding))
            .bg(theme::bg())
            .border_1()
            .border_color(theme::border_strong())
            .shadow(theme::floating_shadow())
            .overflow_hidden()
            .opacity(opacity)
            .child(
                div()
                    .h(px(40.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .bg(theme::surface())
                    .border_b_1()
                    .border_color(theme::border())
                    .child(crate::companion_reading::companion_dot(14.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.0))
                            .font_weight(theme::strong())
                            .child(flight.title.clone()),
                    ),
            )
            .into_any_element(),
    )
}
