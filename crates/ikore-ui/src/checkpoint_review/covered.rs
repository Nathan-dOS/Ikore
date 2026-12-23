//! The screen under a review. The page hides every pixel of it, so nothing of it is painted, but it
//! is still laid out: what its elements remember, such as how far a list was scrolled, lives only
//! while they are part of the frame, and the developer comes back to it.

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Window,
};

pub(crate) struct Covered {
    child: AnyElement,
    hidden: bool,
}

/// Paints the element unless `hidden`.
pub(crate) fn covered(child: impl IntoElement, hidden: bool) -> Covered {
    Covered {
        child: child.into_any_element(),
        hidden,
    }
}

impl IntoElement for Covered {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Covered {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.hidden {
            self.child.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext, div, point, prelude::*, px};

    struct Screen {
        hidden: bool,
    }

    impl Render for Screen {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(covered(
                div().id("long").h(px(100.0)).overflow_y_scroll().child(
                    div()
                        .h(px(900.0))
                        .debug_selector(|| "inside".into())
                        .child("text"),
                ),
                self.hidden,
            ))
        }
    }

    /// The scroll of this list lives in its element alone: a frame without it would lose it.
    #[gpui::test]
    fn what_a_hidden_screen_remembers_is_kept(cx: &mut TestAppContext) {
        let (screen, visual) = cx.add_window_view(|_, _| Screen { hidden: false });
        let top = |visual: &mut gpui::VisualTestContext| {
            visual.run_until_parked();
            visual.debug_bounds("inside").unwrap().origin.y
        };
        let start = top(visual);
        visual.simulate_event(gpui::ScrollWheelEvent {
            position: point(px(20.0), px(20.0)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
            ..Default::default()
        });
        assert_eq!(top(visual), start - px(120.0));
        // The places of elements are written when they are painted, so they are read once it is back.
        for _ in 0..3 {
            screen.update(visual, |screen, cx| {
                screen.hidden = true;
                cx.notify();
            });
            visual.run_until_parked();
        }
        screen.update(visual, |screen, cx| {
            screen.hidden = false;
            cx.notify();
        });
        assert_eq!(top(visual), start - px(120.0));
    }
}
