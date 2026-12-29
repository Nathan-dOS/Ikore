//! The six pairs side by side, for the captures only: the same words, sizes and ink of today in
//! each pair, so what differs is the typeface. A pair is drawn without being the active one.

use gpui::{
    AnyElement, App, Div, FontWeight, SharedString, TextRun, Window, div, font, prelude::*, px,
};

use super::geometry::outline;
use super::typography::{PROFILES, Typography, V4};
use crate::theme;

const PATH: &str = "src/logs/filters.rs";
const ALIKE: &str = "Il1 O0 rn m \u{e7}\u{e3} e\u{301} {} [] ()";
const SIGNS: &str = "!= == -> => :: \u{2192} \u{2713} \u{2502}\u{251c}\u{2500}";

/// The outline of a control in the approved profiles, in pixels (`4G`, 4.3).
fn control_outline(id: &str) -> (f32, f32) {
    match id {
        "industrial" => (2.0, 2.0),
        "high-contrast" => (2.0, 4.0),
        _ => (1.0, 6.0),
    }
}

pub(crate) fn sheet(window: &Window, cx: &App) -> AnyElement {
    let card = |look: &'static Typography| card(look, window, cx);
    let sheet = div()
        .id("font-specimen")
        .debug_selector(|| "font-specimen".into())
        .absolute()
        .inset_0()
        .occlude()
        .bg(theme::canvas())
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(strip(&V4, window))
        .children(PROFILES.chunks(3).map(|row| {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .gap(px(10.0))
                .children(row.iter().map(card))
        }));
    // Over the button of the Companion.
    gpui::deferred(sheet).with_priority(30).into_any_element()
}

/// The v4 in one line, to compare with.
fn strip(look: &Typography, window: &Window) -> Div {
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .flex()
        .items_center()
        .gap(px(14.0))
        .font_family(look.interface)
        .text_size(px(13.0))
        .text_color(theme::text())
        .child(div().font_weight(look.strong).child("Today"))
        .child("Remember filters per branch")
        .child(code(look, PATH).text_color(theme::text_muted()))
        .child(code(look, SIGNS).text_color(theme::text_muted()))
        .child(measure(look, window))
}

fn card(look: &'static Typography, window: &Window, cx: &App) -> Div {
    let (width, radius) = control_outline(look.id);
    let ready = super::font_catalog::ready(look, cx);
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(theme::RADIUS_CARD))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(3.0))
        .font_family(look.interface)
        .text_size(px(13.0))
        .text_color(theme::text())
        .child(
            line()
                .child(
                    div()
                        .text_size(px(17.0))
                        .font_weight(look.strong)
                        .child(look.title),
                )
                .child(div().flex_1())
                .when(!ready, |row| {
                    row.child(
                        div()
                            .text_color(theme::danger())
                            .child("This profile is unavailable."),
                    )
                })
                .child(control("Cancel", width, radius))
                .child(control("Apply", width, radius).font_weight(look.strong)),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child(format!("{} \u{b7} {}", look.interface, look.code)),
        )
        .child(
            line()
                .child(
                    div()
                        .font_weight(look.strong)
                        .child("Remember filters per branch"),
                )
                .child(code(look, "a18f0d2").text_color(theme::text_muted())),
        )
        .child(
            line()
                .child("Edited")
                .child(code(look, PATH).font_weight(look.strong))
                .child("in")
                .child(code(look, "filters_by_branch")),
        )
        .child(log(
            look,
            "14:08:23.041",
            "cargo test filters_by_branch",
            "",
        ))
        .child(log(look, "14:08:27.118", "18 passed", "04m 32s"))
        .child(
            log(look, "14:09:02.530", "error[E0308]", "mismatched types")
                .text_color(theme::danger()),
        )
        .child(code(look, "let id = old_id.unwrap_or(0);"))
        .child(code(look, ALIKE))
        .child(code(look, SIGNS))
        .child(weights(look.interface))
        .child(weights(look.code))
        .child(measure(look, window))
}

fn line() -> Div {
    div().flex().items_center().gap(px(8.0))
}

fn code(look: &Typography, words: &'static str) -> Div {
    div()
        .whitespace_nowrap()
        .font_family(look.code)
        .child(words)
}

fn log(look: &Typography, at: &'static str, what: &'static str, more: &'static str) -> Div {
    line()
        .whitespace_nowrap()
        .font_family(look.code)
        .child(div().text_color(theme::text_muted()).child(at))
        .child(what)
        .child(more)
}

fn control(label: &'static str, width: f32, radius: f32) -> Div {
    outline(
        div().px(px(10.0)).py(px(3.0)),
        theme::text_muted(),
        width,
        radius,
    )
    .child(label)
}

fn weights(family: &'static str) -> Div {
    let word = |weight, word: &'static str| div().font_weight(weight).child(word);
    line()
        .font_family(family)
        .text_size(px(12.0))
        .child(word(FontWeight::NORMAL, "Regular"))
        .child(word(FontWeight::MEDIUM, "Medium"))
        .child(word(FontWeight::SEMIBOLD, "Semibold"))
        .child(word(FontWeight::BOLD, "Bold"))
        .child(word(FontWeight::NORMAL, "Italic").italic())
        .child(word(FontWeight::SEMIBOLD, "Both").italic())
}

/// How wide the path is, as GPUI lays it out.
fn measure(look: &Typography, window: &Window) -> Div {
    let run = TextRun {
        len: PATH.len(),
        font: font(look.code),
        color: theme::text().into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let path = window
        .text_system()
        .shape_line(SharedString::from(PATH), px(13.0), &[run], None);
    div()
        .text_size(px(11.0))
        .text_color(theme::text_muted())
        .child(format!("{PATH} is {:.1} px wide", f32::from(path.width)))
}
