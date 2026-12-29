//! The rows of a quota, the same in the card, in Settings and in the panel of an agent: what is
//! left, in words and as a bar with the face of its provider.

use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui::{AnyElement, Div, SharedString, div, prelude::*, px, relative};
use ikore_core::terminals::CliBackend;

use super::draw::Line;
use super::reading::{Bar, Reading, clock, short_span};
use crate::coded_text::CodedText;
use crate::icons::Icon;
use crate::theme;

/// Amber and an icon below 30%; never the red of a failure (`F28-C4-4F-3`).
fn figure(bar: &Bar, words: String, faded: bool, size: f32, icon: f32) -> Div {
    let ink = if bar.is_low() {
        theme::warning()
    } else if faded {
        theme::text_muted()
    } else {
        theme::text()
    };
    let glyph = if bar.is_over() {
        Some(Icon::Clock)
    } else {
        bar.is_low().then_some(Icon::TriangleAlert)
    };
    let word_ink = theme::words(ink);
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(size))
        .text_color(word_ink)
        .children(glyph.map(|glyph| crate::widgets::icon(glyph, px(icon), ink)))
        .child(words)
}

/// When the bar at `place` of a card that opens starts to come down: after the card is there, each
/// one a little after the one above. One without a number has nothing to come down to.
fn turn(bar: &Bar, place: Option<usize>) -> Option<Duration> {
    place
        .filter(|_| bar.left.is_some())
        .map(|place| Duration::from_millis(120 + 60 * place as u64))
}

/// A window of the account.
fn row(
    id: &str,
    backend: CliBackend,
    bar: &Bar,
    stale: bool,
    now: DateTime<Utc>,
    place: Option<usize>,
) -> AnyElement {
    let selector = id.to_owned();
    let muted = |text: String| {
        div()
            .text_size(px(12.0))
            .text_color(theme::text_muted())
            .child(text)
    };
    let note = |text: String| {
        div()
            .mt(px(5.0))
            .text_size(px(11.5))
            .text_color(theme::text_subtle())
            .child(text)
    };
    let mut head = div()
        .w_full()
        .min_w_0()
        .mb(px(6.0))
        .flex()
        .items_center()
        .gap(px(8.0));
    let mut below = None;
    if bar.left.is_none() {
        head = head.child(
            div()
                .text_size(px(12.5))
                .text_color(theme::text())
                .child(bar.name.clone()),
        );
        let at = bar
            .resets_at
            .map_or_else(String::new, |at| format!(" at {}", clock(at, now)));
        below = Some(note(format!("Reset{at} · waiting for the next reading")));
    } else {
        let words = if bar.is_over() {
            "Limit reached".to_owned()
        } else {
            bar.words()
        };
        head = head
            .child(figure(bar, words, stale, 15.0, 14.0).font_weight(theme::strong()))
            .child(muted(bar.name.clone()))
            .child(div().flex_1().min_w_0());
        if let Some(reset) = bar.resets_at {
            let span = crate::quota_bar::until(reset - now);
            head = head.child(if bar.is_over() {
                let far = if reset - now > chrono::Duration::days(1) {
                    format!(", {span}")
                } else {
                    String::new()
                };
                muted(format!("back at {}{far}", clock(reset, now))).text_color(theme::text())
            } else {
                muted(format!("resets {span}"))
            });
        }
        if let Some(at) = bar.runs_out.filter(|_| !stale && !bar.is_over()) {
            let when = if at - now > chrono::Duration::days(1) {
                format!("in ~{}", short_span(at - now))
            } else {
                format!("~{}", clock(at, now))
            };
            below = Some(note(format!("runs out {when} at this pace")));
        }
    }
    div()
        .debug_selector(move || selector.clone())
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(head)
        .child(track(
            id,
            Line::new(
                format!("{id}:line"),
                backend,
                bar.left.unwrap_or(0.0) as f32,
            )
            .faded(stale)
            .comes_down(turn(bar, place)),
            bar.pace.filter(|_| !bar.is_over()),
        ))
        .children(below)
        .into_any_element()
}

/// The bar, with the mark of how much would be left at an even pace.
fn track(id: &str, line: Line, pace: Option<f32>) -> Div {
    let selector = format!("{id}:bar");
    let mark = format!("{selector}:pace");
    div()
        .debug_selector(move || selector.clone())
        .relative()
        .w_full()
        .min_w_0()
        .flex()
        .child(line)
        .children(pace.map(|pace| {
            // Cut out of the bar, or it would be lost on it.
            div()
                .debug_selector(move || mark.clone())
                .absolute()
                .top(px(-3.0))
                .bottom(px(-3.0))
                .left(relative(pace.clamp(0.0, 1.0)))
                .ml(px(-2.25))
                .w(px(4.5))
                .flex()
                .justify_center()
                .bg(theme::surface_raised())
                .child(div().w(px(1.5)).h_full().bg(theme::text_muted()))
        }))
}

/// The limit of one model, or a window of the other group: one line.
fn slim_row(
    id: &str,
    backend: CliBackend,
    bar: &Bar,
    stale: bool,
    now: DateTime<Utc>,
    place: Option<usize>,
) -> AnyElement {
    let selector = id.to_owned();
    let reset = bar
        .resets_at
        .filter(|_| bar.left.is_some())
        .map(|reset| short_span(reset - now))
        .unwrap_or_default();
    let words = if bar.left.is_some() {
        bar.words()
    } else {
        "reset".to_owned()
    };
    let figure = figure(bar, words, stale, 12.0, 11.0);
    div()
        .debug_selector(move || selector.clone())
        .w_full()
        .min_w_0()
        .min_h(px(24.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(62.0))
                .flex_shrink_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(bar.name.clone()),
        )
        .child(div().w(px(84.0)).flex_shrink_0().child(figure))
        .child(
            track(
                id,
                Line::new(
                    format!("{id}:line"),
                    backend,
                    bar.left.unwrap_or(0.0) as f32,
                )
                .slim()
                .faded(stale)
                .comes_down(turn(bar, place)),
                None,
            )
            .flex_1(),
        )
        .child(
            div()
                .w(px(38.0))
                .flex_shrink_0()
                .text_right()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(reset),
        )
        .into_any_element()
}

fn heading(name: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.5))
        .text_color(theme::text_subtle())
        .child(name.into())
}

/// Everything a CLI reported, in parts: the account, the other group, the models. `id` names the
/// place they are shown in. In a card that `opens`, the bars start full and come down.
pub(crate) fn parts(id: &str, reading: &Reading, now: DateTime<Utc>, opens: bool) -> Vec<Div> {
    let backend = reading.backend;
    let mut parts = Vec::new();
    if let Some(silence) = &reading.silence {
        parts.push(
            div()
                .text_size(px(12.5))
                .line_height(px(19.0))
                .text_color(theme::text_muted())
                .child(CodedText::quoted(silence)),
        );
        return parts;
    }
    let several = !reading.others.is_empty();
    parts.extend((!reading.bars.is_empty()).then(|| {
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .children(
                reading
                    .group
                    .clone()
                    .filter(|_| several)
                    .map(|name| heading(name).mb(px(-6.0))),
            )
            .children(reading.bars.iter().enumerate().map(|(index, bar)| {
                row(
                    &format!("{id}:{index}"),
                    backend,
                    bar,
                    reading.stale,
                    now,
                    opens.then_some(index),
                )
            }))
    }));
    let slim = |name: Option<&String>, key: &str, bars: &[Bar], above: usize| {
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .children(name.map(|name| heading(name.clone()).mb(px(4.0))))
            .children(bars.iter().enumerate().map(|(index, bar)| {
                slim_row(
                    &format!("{id}:{key}:{index}"),
                    backend,
                    bar,
                    reading.stale,
                    now,
                    opens.then_some(above + index),
                )
            }))
    };
    let mut above = reading.bars.len();
    for (group, (name, bars)) in reading.others.iter().enumerate() {
        parts.push(slim(Some(name), &format!("other-{group}"), bars, above));
        above += bars.len();
    }
    if !reading.models.is_empty() {
        parts.push(slim(None, "model", &reading.models, above));
    }
    parts
}

#[cfg(test)]
mod tests {
    use gpui::{Refineable, Style, Styled};

    use super::*;
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::appearance::surface_tests::contrast;
    use crate::theme::{ThemeMode, ThemeTestGuard};

    fn style(mut view: impl Styled) -> Style {
        let mut style = Style::default();
        style.refine(view.style());
        style
    }

    #[test]
    fn quota_ring_low_figure_uses_word_ink_across_profiles() {
        let _guard = ThemeTestGuard::new();
        let low = Bar {
            name: "Weekly".into(),
            left: Some(29.9),
            minutes: Some(10_080),
            resets_at: None,
            pace: None,
            runs_out: None,
        };
        let normal = Bar {
            left: Some(30.0),
            ..low.clone()
        };
        assert!(low.is_low());
        assert!(!normal.is_low());

        for profile in &PROFILES {
            let floor = if profile.id() == "high-contrast" {
                7.0
            } else {
                4.5
            };
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                let look = Look { profile, mode };
                profiles::set_active(look);
                let p = look.palette();
                let rendered = style(figure(&low, low.words(), false, 15.0, 14.0));
                let expected = theme::words(theme::warning());
                assert_eq!(
                    rendered.text.color,
                    Some(expected.into()),
                    "{}: low quota figure must use warning word ink",
                    look.label()
                );
                for ground in [theme::surface(), theme::surface_raised(), gpui::rgb(p.lit)] {
                    let ratio = contrast(expected, ground);
                    assert!(
                        ratio >= floor,
                        "{}: low quota figure gave {ratio:.2} < {floor}",
                        look.label()
                    );
                }
            }
        }
    }
}
