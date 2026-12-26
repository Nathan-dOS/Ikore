//! Shapes a profile changes without moving anything.

use gpui::{Hsla, Styled, div, prelude::*, px};

/// An outline of `width` pixels that takes the room of one. The element keeps a border of 1 px,
/// and a layer out of the layout paints the whole outline over it and inwards, so the words, the
/// size and the place to click stay where they are. The layer has the very edges of the element:
/// one that began inside the border would leave a gap where the scale of the screen rounds them
/// apart. GPUI has no inner shadow.
///
/// The element becomes `relative`, so one that is `absolute` goes inside another. The layer covers
/// the border: a colour that changes with the pointer or the focus has to be asked for here.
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
    element.relative().child(
        div()
            .debug_selector(|| "outline".into())
            .absolute()
            .top(px(-1.0))
            .bottom(px(-1.0))
            .left(px(-1.0))
            .right(px(-1.0))
            .rounded(px(radius))
            .border(px(width))
            .border_color(color),
    )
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
