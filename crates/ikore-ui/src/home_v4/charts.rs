//! The charts of the week, in grey: colour is only for what failed (`QH6`). Each day has a column
//! of its own, with its name centred under its bar (`N235`).

use gpui::{AnyElement, Div, Rgba, SharedString, canvas, div, prelude::*, px, relative};

use crate::appearance::geometry::Surface;
use crate::pipelines_v4::world::Point2;
use crate::pulsations_v4::pen::Pen;
use crate::theme;

const BARS: f32 = 82.0;
const LINE: f32 = 62.0;
const SPARK: [f32; 2] = [58.0, 18.0];

/// The two greys: what is counted first, and the rest.
pub(crate) fn strong() -> Rgba {
    theme::mix(theme::text(), theme::surface(), 0.56)
}

pub(crate) fn soft() -> Rgba {
    theme::mix(theme::text(), theme::surface(), 0.25)
}

/// The points of a week, where a day without a value leaves the line whole.
fn points(values: &[Option<f32>], [width, height]: Point2, from_zero: bool) -> Vec<Point2> {
    let known: Vec<f32> = values.iter().flatten().copied().collect();
    let most = known.iter().copied().fold(f32::MIN, f32::max);
    let least = if from_zero {
        0.0
    } else {
        known.iter().copied().fold(f32::MAX, f32::min)
    };
    let room = height - 6.0;
    values
        .iter()
        .enumerate()
        .filter_map(|(index, value)| {
            let part = if most - least > f32::EPSILON {
                ((*value)? - least) / (most - least)
            } else {
                value.map(|_| if from_zero && most <= 0.0 { 0.0 } else { 0.5 })?
            };
            Some([
                (index as f32 + 0.5) * width / values.len() as f32,
                height - 3.0 - part * room,
            ])
        })
        .collect()
}

/// The line beside a number.
pub(crate) fn spark(values: Vec<Option<f32>>, ink: Rgba) -> Div {
    div().flex_shrink_0().w(px(SPARK[0])).h(px(SPARK[1])).child(
        canvas(
            |_, _, _| {},
            move |area, _, window, cx| {
                let mut pen = Pen::new(window, cx, area);
                let line = points(&values, SPARK, false);
                match line.as_slice() {
                    [] => {}
                    // One day alone is a point.
                    [only] => pen.disc(*only, 1.8, ink),
                    line => pen.stroke(line, 1.5, ink),
                }
                pen.strokes();
            },
        )
        .size_full(),
    )
}

/// A column for each day: `draw` what stands on it, and its name under it.
fn days(id: &'static str, names: &[String], columns: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .children(
            columns
                .into_iter()
                .zip(names)
                .enumerate()
                .map(|(index, (column, name))| {
                    let today = index + 1 == names.len();
                    let selector = format!("{id}-day:{index}");
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(5.0))
                        .child(column)
                        .child(
                            div()
                                .debug_selector(move || selector.clone())
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(if today {
                                    theme::text_muted()
                                } else {
                                    theme::text_subtle()
                                })
                                .child(name.clone()),
                        )
                }),
        )
}

/// Bars of two parts, the first one below.
pub(crate) fn bars(
    id: &'static str,
    names: &[String],
    values: Vec<(f32, f32)>,
    [below, above]: [Rgba; 2],
    tips: Vec<String>,
) -> Div {
    let most = values
        .iter()
        .map(|(a, b)| a + b)
        .fold(0.0, f32::max)
        .max(f32::EPSILON);
    let room = BARS - 4.0;
    let columns = values
        .into_iter()
        .zip(tips)
        .enumerate()
        .map(|(index, ((first, second), tip))| {
            // A value that is there is always seen.
            let height = |value: f32| {
                if value > 0.0 {
                    (value / most * room).max(2.0)
                } else {
                    0.0
                }
            };
            let (first, second) = (height(first), height(second));
            let selector = format!("{id}-bar:{index}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .w_full()
                .h(px(BARS))
                .flex()
                .flex_col()
                .items_center()
                .justify_end()
                .tooltip(crate::widgets::text_tooltip(tip))
                .child(
                    div()
                        .w(relative(0.56))
                        .max_w(px(30.0))
                        .rounded_t(px(2.0))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .when(first + second <= 0.0, |bar| {
                            bar.h(px(1.0)).bg(theme::border_strong())
                        })
                        .child(div().w_full().h(px(second)).bg(above))
                        .child(div().w_full().h(px(first)).bg(below)),
                )
                .into_any_element()
        })
        .collect();
    days(id, names, columns)
}

/// A line over the days, from zero.
pub(crate) fn line(
    id: &'static str,
    names: &[String],
    values: Vec<Option<f32>>,
    tips: Vec<String>,
) -> Div {
    let ink = strong();
    let count = values.len();
    let columns = (0..count)
        .zip(tips)
        .map(|(index, tip)| {
            let selector = format!("{id}-point:{index}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .w_full()
                .h(px(LINE))
                .rounded(px(5.0))
                .hover(|column| column.bg(theme::hover_bg()))
                .tooltip(crate::widgets::text_tooltip(tip))
                .into_any_element()
        })
        .collect();
    div().relative().child(days(id, names, columns)).child(
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(LINE))
            .child(
                canvas(
                    |_, _, _| {},
                    move |area, _, window, cx| {
                        let size = [f32::from(area.size.width), LINE];
                        let mut pen = Pen::new(window, cx, area);
                        let line = points(&values, size, true);
                        if line.len() > 1 {
                            pen.stroke(&line, 1.8, ink);
                            pen.strokes();
                        }
                        for point in line {
                            pen.disc(point, 3.4, ink);
                            pen.disc(point, 1.9, theme::surface());
                        }
                    },
                )
                .size_full(),
            ),
    )
}

/// A name, how much of the largest it is, and its value.
pub(crate) fn rows(values: Vec<(String, f32, String)>, ink: Rgba) -> Div {
    let most = values
        .iter()
        .map(|(_, value, _)| *value)
        .fold(0.0, f32::max)
        .max(f32::EPSILON);
    div()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .children(values.into_iter().map(|(name, value, words)| {
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .text_size(px(12.5))
                .child(div().w(px(92.0)).flex_shrink_0().truncate().child(name))
                .child(
                    div()
                        .flex_1()
                        .h(px(5.0))
                        .rounded_full()
                        .track(theme::mix(theme::text(), theme::surface(), 0.08))
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .w(relative((value / most).clamp(0.02, 1.0)))
                                .bg(ink),
                        ),
                )
                .child(
                    div()
                        .min_w(px(44.0))
                        .flex_shrink_0()
                        .text_right()
                        .font_family(theme::code_font())
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(words),
                )
        }))
}

pub(crate) fn legend(entries: &[(Rgba, &'static str)]) -> Div {
    div()
        .flex()
        .gap(px(12.0))
        .text_size(px(11.5))
        .text_color(theme::text_muted())
        .children(entries.iter().map(|(color, words)| {
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().size(px(8.0)).rounded(px(2.0)).bg(*color))
                .child(*words)
        }))
}
