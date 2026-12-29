//! The whole button plays its icon, not only the drawing in it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Div, Element, ElementId, FocusHandle, GlobalElementId,
    Hitbox, HitboxBehavior, InspectorElementId, IntoElement, KeyDownEvent, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, SharedString, Stateful, Window, prelude::*,
};

/// What an icon needs to know about the button around it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AreaSignal {
    pub(crate) hovered: bool,
    /// Focus that came from the keyboard: the focus a click leaves behind plays nothing.
    pub(crate) focused: bool,
    /// How many times the button was pressed.
    pub(crate) presses: u64,
}

thread_local! {
    static AREAS: RefCell<Vec<AreaSignal>> = const { RefCell::new(Vec::new()) };
}

/// The button being laid out or painted right now, if it is a [`LiveArea`].
pub(crate) fn current_area() -> Option<AreaSignal> {
    AREAS.with_borrow(|areas| areas.last().copied())
}

fn within<R>(signal: AreaSignal, f: impl FnOnce() -> R) -> R {
    AREAS.with_borrow_mut(|areas| areas.push(signal));
    let result = f();
    AREAS.with_borrow_mut(|areas| areas.pop());
    result
}

#[derive(Clone, Default)]
struct AreaState {
    focus: Option<FocusHandle>,
    hovered: bool,
    presses: Rc<Cell<u64>>,
}

/// A button whose icon answers to all of it: pointer, keyboard focus and press.
pub(crate) struct LiveArea {
    id: ElementId,
    button: Option<Stateful<Div>>,
    focus: Option<FocusHandle>,
}

impl LiveArea {
    /// `focus` is the handle of a button whose focus somebody else moves.
    pub(crate) fn new(
        id: impl Into<SharedString>,
        button: Stateful<Div>,
        focus: Option<FocusHandle>,
    ) -> Self {
        Self {
            id: ElementId::Name(id.into()),
            button: Some(button),
            focus,
        }
    }

    fn state(&self, id: Option<&GlobalElementId>, window: &mut Window) -> AreaState {
        let Some(id) = id else {
            return AreaState::default();
        };
        window.with_element_state::<AreaState, _>(id, |state, _| {
            let state = state.unwrap_or_default();
            (state.clone(), state)
        })
    }

    fn signal(&self, state: &AreaState, hovered: bool, window: &Window) -> AreaSignal {
        AreaSignal {
            hovered,
            focused: window.focus_visible()
                && self
                    .focus
                    .as_ref()
                    .is_some_and(|handle| handle.is_focused(window)),
            presses: state.presses.get(),
        }
    }
}

impl IntoElement for LiveArea {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for LiveArea {
    type RequestLayoutState = AnyElement;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        if self.focus.is_none()
            && let Some(id) = global_id
        {
            self.focus = window.with_element_state::<AreaState, _>(id, |state, _| {
                let mut state = state.unwrap_or_default();
                let focus = state
                    .focus
                    .get_or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true))
                    .clone();
                (Some(focus), state)
            });
        }
        let mut button = self.button.take().expect("a live area is laid out once");
        if let Some(focus) = &self.focus {
            button = button.track_focus(focus);
        }
        let mut button = button.into_any_element();
        (button.request_layout(window, cx), button)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        button: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let state = self.state(global_id, window);
        let signal = self.signal(&state, state.hovered, window);
        within(signal, || button.prepaint(window, cx));
        hitbox
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        button: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let hovered = hitbox.is_hovered(window);
        let mut state = self.state(global_id, window);
        state.hovered = hovered;
        if let Some(id) = global_id {
            let kept = state.clone();
            window.with_element_state::<AreaState, _>(id, |_, _| ((), kept));
        }
        let signal = self.signal(&state, hovered, window);

        let moved = hitbox.clone();
        window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
            if phase == DispatchPhase::Bubble && moved.is_hovered(window) != hovered {
                window.refresh();
            }
        });
        let (pressed, presses) = (hitbox.clone(), Rc::clone(&state.presses));
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
            // Capture: the button may stop the event on its way back up.
            if phase == DispatchPhase::Capture
                && event.button == MouseButton::Left
                && pressed.is_hovered(window)
            {
                presses.set(presses.get() + 1);
                window.refresh();
            }
        });
        if let Some(focus) = self.focus.clone() {
            let presses = Rc::clone(&state.presses);
            window.on_key_event(move |event: &KeyDownEvent, phase, window, _| {
                if phase == DispatchPhase::Capture
                    && !event.is_held
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    && focus.is_focused(window)
                {
                    presses.set(presses.get() + 1);
                    window.refresh();
                }
            });
        }

        within(signal, || button.paint(window, cx));
    }
}
