//! The sheet: the one look of everything that opens over the screen.
//!
//! A sheet has no boxes inside it. A hairline tells its parts apart, and its choices hang from
//! a line with a node each, as the agents of a pipeline do: the current one is lit.

use std::time::Duration;

use gpui::{
    AnimationExt, AnyElement, Div, Rgba, SharedString, Stateful, Styled, div, linear_color_stop,
    linear_gradient, prelude::*, px,
};

use crate::appearance::geometry::{Side, Surface, sheet_radius};
use crate::theme;

/// Where the line of nodes runs, from the left edge of the sheet.
const LINE_X: f32 = 21.0;
/// Where the words start, beside the line.
pub(crate) const TEXT_X: f32 = 38.0;
pub(crate) const ROW_HEIGHT: f32 = 34.0;

/// The ground, the edge and the shadow of a sheet.
pub(crate) fn look<E: Styled + ParentElement + InteractiveElement + FluentBuilder>(
    element: E,
) -> E {
    let ground = theme::surface_raised();
    let lit = theme::mix(theme::text(), ground, 0.035);
    element
        .rounded(px(sheet_radius()))
        .border_1()
        .border_color(crate::appearance::profiles::active().sheet_edge())
        .control_edge(None)
        .bg(linear_gradient(
            180.0,
            linear_color_stop(lit, 0.0),
            linear_color_stop(ground, 0.4),
        ))
        .shadow(theme::floating_shadow())
}

/// A sheet comes down a few pixels as it appears; with reduced motion it is just there.
pub(crate) fn arrive(id: &'static str, sheet: Div) -> AnyElement {
    if crate::motion::reduced_motion() {
        return sheet.into_any_element();
    }
    sheet
        .with_animation(
            id,
            gpui::Animation::new(Duration::from_millis(140))
                .with_easing(crate::motion::ease_out_cubic),
            |sheet, part| sheet.opacity(part).mt(px(-4.0 * (1.0 - part))),
        )
        .into_any_element()
}

/// The first line of a sheet: what it is, and its few actions.
pub(crate) fn head(title: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .h(px(42.0))
        .pl(px(16.0))
        .pr(px(8.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .divider(Side::Bottom)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.5))
                .font_weight(theme::strong())
                .text_color(theme::text())
                .child(title.into()),
        )
}

/// The name of a group of choices.
pub(crate) fn group(name: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .pt(px(10.0))
        .pb(px(3.0))
        .pl(px(16.0))
        .text_size(px(11.5))
        .text_color(theme::text_subtle())
        .child(name.into())
}

/// What hangs from the line at a row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Node {
    /// The one in use: lit, with a halo.
    Current,
    /// One that could be chosen.
    Choice,
    /// One that does not exist yet.
    New,
    /// Something that happened, in the colour of what it was.
    Event(Rgba),
}

/// The line beside a row, with its node. `first` and `last` end the line at the node.
pub(crate) fn node(kind: Node, first: bool, last: bool) -> Div {
    const CENTRE: f32 = ROW_HEIGHT * 0.5;
    let ground = theme::surface_raised();
    let line = |piece: Div| {
        piece
            .absolute()
            .left(px(LINE_X - 0.75))
            .w(px(1.5))
            .bg(theme::border_strong())
    };
    let dot = |size: f32| {
        div()
            .absolute()
            .left(px(LINE_X - size * 0.5))
            .top(px(CENTRE - size * 0.5))
            .size(px(size))
            .rounded_full()
    };
    let rail = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .w(px(TEXT_X))
        .when(!first, |rail| rail.child(line(div()).top_0().h(px(CENTRE))))
        .when(!last, |rail| {
            // One pixel into the next row, or a fractional scale leaves a gap in the line.
            rail.child(line(div()).top(px(CENTRE)).bottom(px(-1.0)))
        });
    match kind {
        Node::Current => rail
            .child(dot(17.0).bg(theme::mix(theme::accent(), ground, 0.24)))
            .child(dot(8.0).bg(theme::accent())),
        Node::Choice => rail.child(
            dot(9.0)
                .bg(ground)
                .border(px(1.5))
                .border_color(theme::text_subtle()),
        ),
        Node::New => rail.child(
            dot(17.0)
                .bg(theme::mix(theme::accent(), ground, 0.16))
                .flex()
                .items_center()
                .justify_center()
                .child(crate::widgets::icon(
                    crate::icons::Icon::Plus,
                    px(11.0),
                    theme::accent(),
                )),
        ),
        Node::Event(color) => rail
            .child(dot(15.0).bg(theme::mix(color, ground, 0.22)))
            .child(dot(7.0).bg(color)),
    }
}

/// A choice on the line. `lit` is the one the keyboard is on.
pub(crate) fn row(
    id: impl Into<SharedString>,
    kind: Node,
    (first, last): (bool, bool),
    lit: bool,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id.clone())
        .debug_selector(move || selector.to_string())
        .group(id)
        .relative()
        .flex_shrink_0()
        .h(px(ROW_HEIGHT))
        .pl(px(TEXT_X))
        .pr(px(12.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .child(
            div()
                .absolute()
                .top(px(1.0))
                .bottom(px(1.0))
                .left(px(6.0))
                .right(px(6.0))
                .rounded(px(9.0))
                .row_corners()
                .when(lit, |ground| {
                    ground.bg(if crate::appearance::profiles::active().is_v4() {
                        theme::surface_hover()
                    } else {
                        theme::accent_soft()
                    })
                }),
        )
        .hover(|row| {
            row.bg(theme::mix(
                theme::surface_hover(),
                theme::surface_raised(),
                0.5,
            ))
        })
        // From where the words start, and not from the edge: the ring of the keyboard moves the
        // edge, and the line goes on in the rows around this one.
        .child(
            node(kind, first, last)
                .debug_selector(|| "sheet-node".into())
                .top_auto()
                .bottom_auto()
                .left_auto()
                .h(px(ROW_HEIGHT))
                .ml(px(-TEXT_X)),
        )
}

/// Something to act on inside a sheet: no box, a hairline above, and the line that marks what
/// is open, in the colour of what it waits for.
pub(crate) fn entry(tone: Rgba, content: Div) -> Div {
    content.relative().divider(Side::Top).child(
        div()
            .absolute()
            .left_0()
            .top(px(10.0))
            .bottom(px(10.0))
            .w(px(2.5))
            .rounded_r(px(2.0))
            .bg(tone),
    )
}

/// The last line of a sheet: the keys that work in it.
pub(crate) fn keys(pairs: &[(&'static str, &'static str)]) -> Div {
    div()
        .flex_shrink_0()
        .h(px(32.0))
        .px(px(16.0))
        .divider(Side::Top)
        .flex()
        .items_center()
        .gap(px(14.0))
        .text_size(px(11.5))
        .text_color(theme::text_subtle())
        .children(pairs.iter().map(|(key, what)| {
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().text_color(theme::text_muted()).child(*key))
                .child(*what)
        }))
}
