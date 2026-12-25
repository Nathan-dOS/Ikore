//! A scrolled column that holds still while its content changes by itself.
//!
//! The panels of the app show work that goes on: an agent reads one more note, a run starts, a
//! file is held. A line that comes in above what the developer looks at would push it away, and
//! on every line they would have to scroll back. Here the column scrolls by as much as the
//! content moved, in the very frame it moved, so what is under the pointer stays under it.
//!
//! What is looked at is what the pointer is over, or was over last. Before the pointer ever came,
//! it is the first thing in sight, and a column at its top just grows down.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Position, ScrollHandle, SharedString, StatefulInteractiveElement as _, Style,
    Window, point, px,
};

thread_local! {
    /// The columns being laid out, the innermost last, with the marks found in each.
    static OPEN: RefCell<Vec<Vec<(SharedString, LayoutId)>>> = const { RefCell::new(Vec::new()) };
}

/// Says to the column around it where the element it is put in is. It draws nothing and takes no
/// room. The `key` is the same as long as it is the same thing.
pub(crate) fn mark(key: impl Into<SharedString>) -> Mark {
    Mark(key.into())
}

pub(crate) struct Mark(SharedString);

impl IntoElement for Mark {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Mark {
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
        // As large as what it is in.
        let mut style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        style.inset.top = px(0.0).into();
        style.inset.right = px(0.0).into();
        style.inset.bottom = px(0.0).into();
        style.inset.left = px(0.0).into();
        let layout = window.request_layout(style, [], cx);
        OPEN.with_borrow_mut(|open| {
            if let Some(column) = open.last_mut() {
                column.push((self.0.clone(), layout));
            }
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

/// Where something marked is in the content of its column.
#[derive(Debug, Clone, PartialEq)]
struct Place {
    key: SharedString,
    top: f32,
    height: f32,
}

/// What the column remembers from one frame to the next.
#[derive(Debug, Default)]
struct Memory {
    page: SharedString,
    places: Vec<Place>,
    /// How far down the column the pointer is, or was when it left.
    eye: Option<f32>,
}

impl Memory {
    /// How much the content moved under the eye, which is `at` in the content of the last frame.
    /// The smallest thing there tells it best: a line, before the section it is in.
    fn moved(&self, at: f32, now: &[Place]) -> f32 {
        self.places
            .iter()
            .filter(|place| place.top <= at && at < place.top + place.height)
            .filter_map(|place| {
                let same = now.iter().find(|new| new.key == place.key)?;
                Some((place.height, same.top - place.top))
            })
            .min_by(|(a, _), (b, _)| a.total_cmp(b))
            .map_or(0.0, |(_, moved)| moved)
    }
}

#[derive(Default)]
struct Kept {
    scroll: ScrollHandle,
    memory: RefCell<Memory>,
}

/// The column `content`, held still. `page` says what it shows: another page begins where the
/// screen puts it, and is never compared with the one before.
pub(crate) fn steady(
    id: &'static str,
    page: impl Into<SharedString>,
    content: gpui::Stateful<gpui::Div>,
) -> Steady {
    Steady {
        id,
        page: page.into(),
        content: Some(content),
        scroll: None,
    }
}

pub(crate) struct Steady {
    id: &'static str,
    page: SharedString,
    content: Option<gpui::Stateful<gpui::Div>>,
    scroll: Option<ScrollHandle>,
}

impl Steady {
    /// The scroll the screen itself reads or moves.
    pub(crate) fn scroll(mut self, scroll: &ScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }
}

pub(crate) struct Column {
    content: AnyElement,
    marks: Vec<(SharedString, LayoutId)>,
    kept: Rc<Kept>,
    scroll: ScrollHandle,
}

impl IntoElement for Steady {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Steady {
    type RequestLayoutState = Option<Column>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name(self.id.into()))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Option<Column>) {
        let (Some(id), Some(content)) = (id, self.content.take()) else {
            return (window.request_layout(Style::default(), [], cx), None);
        };
        let kept = window.with_element_state(id, |kept: Option<Rc<Kept>>, _| {
            let kept = kept.unwrap_or_default();
            (kept.clone(), kept)
        });
        let scroll = self.scroll.clone().unwrap_or_else(|| kept.scroll.clone());
        let mut content = content.track_scroll(&scroll).into_any_element();
        OPEN.with_borrow_mut(|open| open.push(Vec::new()));
        let layout = content.request_layout(window, cx);
        let marks = OPEN.with_borrow_mut(Vec::pop).unwrap_or_default();
        let column = Column {
            content,
            marks,
            kept,
            scroll,
        };
        (layout, Some(column))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        column: &mut Option<Column>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(column) = column else {
            return;
        };
        let places: Vec<Place> = column
            .marks
            .drain(..)
            .map(|(key, layout)| {
                let place = window.layout_bounds(layout);
                Place {
                    key,
                    top: f32::from(place.top() - bounds.top()),
                    height: f32::from(place.size.height),
                }
            })
            .collect();
        {
            let memory = &mut *column.kept.memory.borrow_mut();
            let offset = column.scroll.offset();
            let down = -f32::from(offset.y);
            if memory.page != self.page {
                memory.page = self.page.clone();
                memory.eye = None;
                memory.places.clear();
            }
            let pointer = window.mouse_position();
            if bounds.contains(&pointer) {
                memory.eye = Some(f32::from(pointer.y - bounds.top()));
            }
            if let Some(eye) = memory.eye.or((down > 0.0).then_some(0.0)) {
                let moved = memory.moved(eye + down, &places);
                if moved != 0.0 {
                    // Past the ends, the column itself goes no further.
                    let down = (down + moved).max(0.0);
                    column.scroll.set_offset(point(offset.x, px(-down)));
                }
            }
            memory.places = places;
        }
        column.content.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        column: &mut Option<Column>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(column) = column {
            column.content.paint(window, cx);
        }
    }
}

#[cfg(test)]
#[path = "steady_tests.rs"]
mod tests;
