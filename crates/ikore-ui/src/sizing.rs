//! Width discipline for controls.
//!
//! A button or a single-line input is only as wide as what the user has to
//! read in it. Left alone, a child of a flex column stretches to the panel
//! (`align-items: stretch`) and `NativeTextInput` fills its parent, which is
//! how a "Filter" menu or an API-key field ended up spanning the whole window.
//! Every shared control helper calls [`StyledExt::self_start`] so it sizes to
//! its content, and every single-line input goes through [`sized_input`] with
//! one of the three widths below; multiline fields use [`text_area`].
use gpui::{
    AlignSelf, AnyElement, App, Bounds, Div, Element, ElementId, Entity, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Styled, Window, div, prelude::*, px,
};

use crate::text_input::NativeTextInput;

/// Numbers and short codes: a threshold, a budget, a wave capacity.
pub(crate) const INPUT_SHORT: Pixels = px(160.0);
/// Names and identifiers: a feature or route name, a model id, a note name.
pub(crate) const INPUT_MEDIUM: Pixels = px(320.0);
/// Paths, URLs, secrets and JSON arguments.
pub(crate) const INPUT_LONG: Pixels = px(560.0);
/// A multiline field stays readable below this width; the Chat composer is
/// the one exception and keeps its column.
pub(crate) const TEXTAREA_MAX: Pixels = px(720.0);

// Shell chrome. The centre column is what is left of the window after these; at the 960 px
// minimum width it must stay above the widest split minimum (660 px, Workspace with its context
// drawer), which is why the context rail folds itself below `CONTEXT_RAIL_AUTO_COLLAPSE_BELOW`.
/// Informational header row.
pub(crate) const HEADER_HEIGHT: Pixels = px(44.0);
/// Status bar (footer).
pub(crate) const STATUS_BAR_HEIGHT: Pixels = px(28.0);
/// Icon + label navigation rail on the left (`N305`, `R141`).
pub(crate) const NAV_RAIL_WIDTH: Pixels = px(74.0);
/// Right work panel when expanded (`300 px` v4 spec).
pub(crate) const CONTEXT_RAIL_WIDTH: Pixels = px(322.0);
/// Window width under which the right panel auto-hides (`N211`: hides completely, no 48px strip).
/// With the 240 px sidebar open, `1080 + 240 = 1320`: both side panels fit at `1440×900`, the
/// right panel folds first at `1280×800`, and both fold at `960×640`.
pub(crate) const CONTEXT_RAIL_AUTO_COLLAPSE_BELOW: Pixels = px(1080.0);

/// The agent console inside an agent's card, header included (ADR-040, M2).
pub(crate) const AGENT_CONSOLE_HEIGHT: Pixels = px(320.0);

pub(crate) trait StyledExt: Styled + Sized {
    /// Sizes the element to its content inside a flex column instead of
    /// stretching it across the container (`align-self: flex-start`).
    fn self_start(mut self) -> Self {
        self.style().align_self = Some(AlignSelf::FlexStart);
        self
    }
}

impl<T: Styled> StyledExt for T {}

/// A single-line input at one of the scale widths, never wider than its panel.
/// Layout tests find these wrappers as `sized-input:<width>`.
pub(crate) fn sized_input(input: Entity<NativeTextInput>, width: Pixels) -> Div {
    div()
        .debug_selector(move || format!("sized-input:{}", f32::from(width)))
        .w(width)
        .max_w_full()
        .flex_shrink_0()
        .child(input)
}

/// Draws `child` with a `rem` of its own, so every text and padding of a region that is
/// measured in rems follows one scale without each of its parts being told.
pub(crate) fn with_rem(rem: Pixels, child: impl IntoElement) -> RemScope {
    RemScope {
        rem,
        child: child.into_any_element(),
    }
}

pub(crate) struct RemScope {
    rem: Pixels,
    child: AnyElement,
}

impl IntoElement for RemScope {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for RemScope {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let layout = window.with_rem_size(Some(self.rem), |window| {
            self.child.request_layout(window, cx)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_rem_size(Some(self.rem), |window| {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_rem_size(Some(self.rem), |window| self.child.paint(window, cx));
    }
}

/// A multiline input that fills its column up to [`TEXTAREA_MAX`].
pub(crate) fn text_area(input: Entity<NativeTextInput>) -> Div {
    div()
        .debug_selector(|| "text-area".into())
        .w_full()
        .max_w(TEXTAREA_MAX)
        .child(input)
}
