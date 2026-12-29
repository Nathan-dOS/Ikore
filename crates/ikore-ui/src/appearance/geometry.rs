//! Shapes a profile changes without moving anything.

use gpui::{Hsla, Styled, div, prelude::*, px};

/// An outline of `width` pixels that takes the room of one. The element keeps a border of 1 px,
/// and a layer out of the layout paints the whole outline over it and inwards, so the words, the
/// size and the place to click stay where they are. The layer has the very edges of the element:
/// one that began inside the border would leave a gap where the scale of the screen rounds them
/// apart. GPUI has no inner shadow.
pub(crate) fn outline<E: Styled + ParentElement>(
    element: E,
    color: impl Into<Hsla>,
    width: f32,
    radius: f32,
) -> E {
    let color = color.into();
    let element = element.border_1().border_color(color).rounded(px(radius));
    if width <= 1.0 {
        return element;
    }
    element.child(layer(color, width).rounded(px(radius)))
}

/// Legacy v4 surfaces keep their original rounding. Profiled looks follow the
/// purpose of the surface, not its size.
pub(crate) trait Surface: Styled + ParentElement + FluentBuilder {
    fn control_corners(self) -> Self {
        let look = super::profiles::active();
        self.when(!look.is_v4(), |s| {
            s.rounded(px(look.profile.shape.control_radius))
        })
    }

    fn card_corners(self) -> Self {
        let look = super::profiles::active();
        self.when(!look.is_v4(), |s| {
            s.rounded(px(look.profile.shape.card_radius))
        })
    }

    fn row_corners(self) -> Self {
        let look = super::profiles::active();
        let shape = look.profile.shape;
        self.when(!look.is_v4(), |s| {
            s.rounded(px(
                ((shape.control_radius + shape.card_radius) * 0.5).round()
            ))
        })
    }

    /// The usual insets leave one pixel to the border. A button with room
    /// inside it can pay for a thicker border or keyboard focus from those
    /// insets. At a fixed height, centring takes care of the vertical axis.
    fn button_space(mut self, horizontal: f32, vertical: f32) -> Self
    where
        Self: gpui::InteractiveElement,
    {
        let primary = self.style().border_color == Some(crate::theme::accent().into());
        let focus = if primary {
            crate::theme::on_accent()
        } else {
            crate::theme::accent()
        };
        self.control_space(horizontal, vertical, focus)
    }

    fn control_space(self, horizontal: f32, vertical: f32, focus: gpui::Rgba) -> Self
    where
        Self: gpui::InteractiveElement,
    {
        self.control_insets(horizontal, horizontal, vertical, focus)
    }

    fn control_insets(mut self, left: f32, right: f32, vertical: f32, focus: gpui::Rgba) -> Self
    where
        Self: gpui::InteractiveElement,
    {
        let look = super::profiles::active();
        if look.is_v4() {
            return self.pl(px(left)).pr(px(right)).py(px(vertical));
        }
        let width = look.profile.shape.outline;
        let focus = focus_ring_color(self.style().border_color, focus);
        self.border(px(width))
            .pl(px((left + 1.0 - width).max(0.0)))
            .pr(px((right + 1.0 - width).max(0.0)))
            .py(px((vertical + 1.0 - width).max(0.0)))
            .focus_visible(move |s| {
                s.border_2()
                    .border_color(focus)
                    .pl(px((left - 1.0).max(0.0)))
                    .pr(px((right - 1.0).max(0.0)))
                    .py(px((vertical - 1.0).max(0.0)))
            })
    }

    /// Do not hide a parent when Tab can reach its children. Give each action
    /// its own keyboard reveal. The existing row, button and hit area stay put.
    fn reveal_action(mut self, group: impl Into<gpui::SharedString>) -> Self
    where
        Self: gpui::StatefulInteractiveElement,
    {
        if super::profiles::active().is_v4() {
            return self;
        }
        let shown = revealed_opacity(self.style());
        self.tab_index(0)
            .opacity(0.0)
            .group_hover(group, move |s| s.opacity(shown))
            .focus_visible(move |s| {
                s.opacity(shown)
                    .bg(crate::theme::surface_raised())
                    .border_2()
                    .border_color(crate::theme::accent())
            })
    }

    /// A square of a few pixels: a checkbox, a run of a strip. The corner of a control would
    /// make a circle of it, which says another thing.
    fn mark_corners(self) -> Self {
        let look = super::profiles::active();
        self.when(!look.is_v4(), |s| {
            s.rounded(px(look.profile.shape.control_radius.min(4.0)))
        })
    }

    /// What is left of a meter, under its fill. Where the divider is as strong as a mark, an
    /// empty bar would read as a full one: the rest of the way is then a thin line, and only
    /// what is done has the height of the bar.
    fn track(self, legacy: gpui::Rgba) -> Self {
        let look = super::profiles::active();
        let ink = crate::theme::border();
        if look.is_v4() {
            return self.bg(legacy);
        }
        if look.profile.shape.divider <= 1.0 {
            return self.bg(ink);
        }
        self.relative().child(
            div()
                .debug_selector(|| "track-line".into())
                .absolute()
                .left_0()
                .right_0()
                .top(gpui::relative(0.5))
                .mt(px(-0.5))
                .h(px(1.0))
                .bg(ink),
        )
    }

    /// The dot or the step of what did not happen yet. It is a ring where its fill would show
    /// more than what is done.
    fn unfilled(self, legacy: gpui::Rgba, ring: gpui::Rgba) -> Self {
        let look = super::profiles::active();
        if look.profile.shape.divider <= 1.0 {
            self.bg(legacy)
        } else {
            self.border_1().border_color(ring)
        }
    }

    /// The keyboard focus of a row, a line or an icon with no border of its own: the ring of the
    /// design, 2 px inside in the action colour, over `ground`. It takes its room from the insets
    /// the element has by now, or from around it, so its words do not move: call it after them.
    /// A mark on the very edge steps inside the ring, which would cover it.
    fn focus_row(self, ground: gpui::Rgba) -> Self
    where
        Self: gpui::InteractiveElement,
    {
        self.focus_ring(ground, None)
    }

    /// [`Self::focus_row`] for quiet words, which take the ink of the text as under the pointer.
    fn focus_row_lit(self, ground: gpui::Rgba) -> Self
    where
        Self: gpui::InteractiveElement,
    {
        self.focus_ring(ground, Some(crate::theme::text()))
    }

    fn focus_ring(mut self, ground: gpui::Rgba, words: Option<gpui::Rgba>) -> Self
    where
        Self: gpui::InteractiveElement,
    {
        let look = super::profiles::active();
        let lit = move |s: gpui::StyleRefinement| match words {
            Some(ink) => s.bg(ground).text_color(ink),
            None => s.bg(ground),
        };
        if look.is_v4() {
            return self.focus_visible(lit);
        }
        let own = self.style().clone();
        let ring = focus_ring_color(own.border_color, crate::theme::accent());
        let [top, bottom] = room_for_ring(
            own.size.height.is_none(),
            own.min_size.height.is_some() || own.max_size.height.is_some(),
            [own.padding.top, own.padding.bottom],
            [own.margin.top, own.margin.bottom],
            [own.border_widths.top, own.border_widths.bottom],
        );
        let [left, right] = room_for_ring(
            own.size.width.is_none(),
            own.min_size.width.is_some() || own.max_size.width.is_some(),
            [own.padding.left, own.padding.right],
            [own.margin.left, own.margin.right],
            [own.border_widths.left, own.border_widths.right],
        );
        self.focus_visible(move |s| {
            let mut s = lit(s).border_2().border_color(ring);
            top.give(&mut s.padding.top, &mut s.margin.top);
            bottom.give(&mut s.padding.bottom, &mut s.margin.bottom);
            left.give(&mut s.padding.left, &mut s.margin.left);
            right.give(&mut s.padding.right, &mut s.margin.right);
            s
        })
    }

    /// The keyboard focus of a link: words of `ink`, underlined, since in most looks that ink is
    /// close to the one around them.
    fn focus_link(self, ink: gpui::Rgba) -> Self
    where
        Self: gpui::InteractiveElement,
    {
        let v4 = super::profiles::active().is_v4();
        self.focus_visible(move |s| {
            let s = s.text_color(ink);
            if v4 { s } else { s.underline() }
        })
    }

    /// A card, track or frame. Its border already takes one pixel.
    fn frame(self) -> Self {
        self.inner_edge(super::profiles::active().profile.shape.divider, None)
    }

    /// The border of a control, including its hover colour on the inner pixel.
    fn control_edge(self, hover: Option<gpui::Rgba>) -> Self
    where
        Self: gpui::InteractiveElement,
    {
        let width = super::profiles::active().profile.shape.outline;
        self.when(width > 1.0 && hover.is_some(), |s| s.group(EDGE_GROUP))
            .inner_edge(width, hover)
    }

    fn inner_edge(mut self, width: f32, hover: Option<gpui::Rgba>) -> Self {
        if width <= 1.0 {
            return self;
        }
        let Some(color) = self.style().border_color else {
            return self;
        };
        let mut edge = layer(color, width).when_some(hover, |edge, ink| {
            edge.group_hover(EDGE_GROUP, |s| s.border_color(ink))
        });
        edge.style().corner_radii = self.style().corner_radii.clone();
        edge.style().border_style = self.style().border_style;
        self.child(edge)
    }

    /// One owner at a panel join. The second pixel is on the inside and
    /// cannot take space from the column or become a pointer target.
    fn divider(self, side: Side) -> Self {
        let ink = crate::theme::border();
        let width = super::profiles::active().profile.shape.divider;
        let area = match side {
            Side::Left => self.border_l_1(),
            Side::Top => self.border_t_1(),
            Side::Bottom => self.border_b_1(),
            Side::Right => self.border_r_1(),
        }
        .border_color(ink);
        area.when(width > 1.0, |area| {
            let line = div().absolute().bg(ink);
            let more = px(width - 1.0);
            area.child(match side {
                Side::Left => line.left_0().top_0().bottom_0().w(more),
                Side::Top => line.top_0().left_0().right_0().h(more),
                Side::Bottom => line.bottom_0().left_0().right_0().h(more),
                Side::Right => line.right_0().top_0().bottom_0().w(more),
            })
        })
    }
}

impl<E: Styled + ParentElement + FluentBuilder> Surface for E {}

/// Where the ring of the keyboard focus finds its two pixels on one side.
#[derive(Clone, Copy)]
enum Room {
    /// The inset gives them.
    Inset(gpui::DefiniteLength),
    /// There is no inset: the element grows into what is around it.
    Around(gpui::Length),
    /// A side of a fixed size keeps its content in the middle.
    Centred,
}

impl Room {
    fn give(self, pad: &mut Option<gpui::DefiniteLength>, margin: &mut Option<gpui::Length>) {
        match self {
            Self::Inset(inset) => *pad = Some(inset),
            Self::Around(around) => *margin = Some(around),
            Self::Centred => {}
        }
    }
}

/// The two sides of one axis. `free` takes the size of its content; `bounded` does too, until a
/// least or a greatest size holds it.
fn room_for_ring(
    free: bool,
    bounded: bool,
    pads: [Option<gpui::DefiniteLength>; 2],
    margins: [Option<gpui::Length>; 2],
    borders: [Option<gpui::AbsoluteLength>; 2],
) -> [Room; 2] {
    use gpui::{AbsoluteLength, DefiniteLength, Length, Rems};
    // The interface is laid out for 16 px a rem; a zoomed one is off by less than a pixel.
    const REM: f32 = 16.0;
    let pixels = |length: AbsoluteLength| match length {
        AbsoluteLength::Pixels(length) => f32::from(length),
        AbsoluteLength::Rems(length) => length.0 * REM,
    };
    let had = borders.map(|border| border.map_or(0.0, pixels));
    std::array::from_fn(|side| {
        let need = (2.0 - had[side]).max(0.0);
        match pads[side] {
            Some(DefiniteLength::Absolute(length)) if pixels(length) >= need => {
                Room::Inset(DefiniteLength::Absolute(match length {
                    AbsoluteLength::Pixels(length) => AbsoluteLength::Pixels(length - px(need)),
                    AbsoluteLength::Rems(length) => {
                        AbsoluteLength::Rems(Rems(length.0 - need / REM))
                    }
                }))
            }
            _ if !free || bounded => {
                // The middle was off by half the line on one side, and stays there.
                let off = had[side] - had[1 - side];
                if off > 0.0 {
                    Room::Inset(px(off).into())
                } else {
                    Room::Centred
                }
            }
            _ => match margins[side] {
                None => Room::Around(px(-need).into()),
                Some(Length::Definite(DefiniteLength::Absolute(AbsoluteLength::Pixels(
                    margin,
                )))) => Room::Around((margin - px(need)).into()),
                Some(_) => Room::Centred,
            },
        }
    })
}

/// The empty piece of a line that pushes the next one to its end. It gives back the `gap` that it
/// takes as one of the pieces. An automatic margin would not do: with one, the layout forgets the
/// gaps of the whole line.
pub(crate) fn spring(gap: f32) -> gpui::Div {
    div().flex_1().mr(px(-gap))
}

const EDGE_GROUP: &str = "appearance-control-edge";

#[derive(Clone, Copy)]
pub(crate) enum Side {
    Left,
    Top,
    Bottom,
    Right,
}

fn layer(color: Hsla, width: f32) -> gpui::Div {
    div()
        .debug_selector(|| "outline".into())
        .absolute()
        .top(px(-1.0))
        .bottom(px(-1.0))
        .left(px(-1.0))
        .right(px(-1.0))
        .border(px(width))
        .border_color(color)
}

/// Moving cards share their radius with the card at rest.
pub(crate) fn card_radius(original: f32) -> f32 {
    let look = super::profiles::active();
    if look.is_v4() {
        original
    } else {
        look.profile.shape.card_radius
    }
}

/// When a 2 px profile already paints the resting border in the focus colour (for example a
/// selected chip), keyboard focus switches to `theme::text()` so the ring stays visible.
pub(crate) fn focus_ring_color(resting: Option<Hsla>, focus: gpui::Rgba) -> gpui::Rgba {
    let width = super::profiles::active().profile.shape.outline;
    if width >= 2.0 && resting == Some(focus.into()) {
        crate::theme::text()
    } else {
        focus
    }
}

/// Preserves an element's configured opacity (for example `0.45` on a disabled control) when
/// [`Surface::reveal_action`] restores it on hover or keyboard focus.
pub(crate) fn revealed_opacity(style: &gpui::StyleRefinement) -> f32 {
    style.opacity.unwrap_or(1.0)
}

pub(crate) fn sheet_radius() -> f32 {
    super::profiles::active().profile.shape.card_radius + 4.0
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, Context, Pixels, Render, TestAppContext, Window};

    use super::*;

    /// Two controls with the same words, with the outline of 1 px and the one of 2 px.
    struct Controls {
        width: f32,
        clicks: usize,
    }

    impl Render for Controls {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().p(px(20.0)).flex().gap(px(6.0)).child(outline(
                div()
                    .id("control")
                    .debug_selector(|| "control".into())
                    .px(px(10.0))
                    .py(px(4.0))
                    .flex()
                    .gap(px(8.0))
                    .on_click(cx.listener(|this, _, _, _| this.clicks += 1))
                    .child(div().debug_selector(|| "words".into()).child("Apply"))
                    .child(div().debug_selector(|| "more".into()).child("now")),
                gpui::black(),
                self.width,
                4.0,
            ))
        }
    }

    fn places(cx: &mut gpui::VisualTestContext) -> [Bounds<Pixels>; 3] {
        ["control", "words", "more"].map(|name| cx.debug_bounds(name).unwrap())
    }

    #[gpui::test]
    fn a_wider_outline_moves_nothing_and_still_takes_the_click(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Controls {
            width: 1.0,
            clicks: 0,
        });
        cx.run_until_parked();
        let thin = places(cx);
        view.update(cx, |view, cx| {
            view.width = 2.0;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(places(cx), thin);
        assert_eq!(cx.debug_bounds("outline").unwrap(), thin[0]);

        // On the second pixel, which the layer above paints.
        let edge = thin[0].origin + gpui::point(px(1.5), px(8.0));
        cx.simulate_click(edge, gpui::Modifiers::none());
        assert_eq!(view.read_with(cx, |view, _| view.clicks), 1);
    }
}
