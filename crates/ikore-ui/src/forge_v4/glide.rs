//! What moves on the Forge: things that slide from where they were to where they are, the thing
//! that grows until it is a page and folds back (`N188`), and what flies to the sheet.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Point, Window, point, px, size,
};

use crate::home_v4::part;
use crate::motion;

/// The tables of the Forge (`5.3`): how long each thing takes.
pub(crate) const OPENS: Duration = Duration::from_millis(460);
pub(crate) const REVEALS: Duration = Duration::from_millis(220);
pub(crate) const CLOSES: Duration = Duration::from_millis(440);
pub(crate) const JOURNEY_OPENS: Duration = Duration::from_millis(480);
pub(crate) const BREAK_OPENS: Duration = Duration::from_millis(440);
pub(crate) const BREAK_REVEALS: Duration = Duration::from_millis(200);
pub(crate) const BREAK_CLOSES: Duration = Duration::from_millis(400);
pub(crate) const FADES: Duration = Duration::from_millis(240);
pub(crate) const LIGHTS: Duration = Duration::from_millis(1_200);
pub(crate) const SLIDES: Duration = Duration::from_millis(340);
pub(crate) const SHAKES: Duration = Duration::from_millis(400);
pub(crate) const TURNS: Duration = Duration::from_millis(340);
pub(crate) const LEAVES: Duration = Duration::from_millis(170);
pub(crate) const ENTERS: Duration = Duration::from_millis(280);
pub(crate) const FLIES: Duration = Duration::from_millis(560);
pub(crate) const LANDS: Duration = Duration::from_millis(680);
pub(crate) const SHEET_LIGHTS: Duration = Duration::from_millis(1_100);
pub(crate) const BLINKS: Duration = Duration::from_millis(1_300);
pub(crate) const PULSES: Duration = Duration::from_millis(1_600);

/// Where things were drawn last, in the window, by their key.
pub(crate) type Places = Rc<RefCell<HashMap<String, Bounds<Pixels>>>>;

#[derive(Default)]
struct Moving {
    from: HashMap<String, Point<Pixels>>,
    since: Option<Instant>,
}

/// The cards of the board: when their order changes, each one slides from its old place.
#[derive(Default, Clone)]
pub(crate) struct Glides(Rc<RefCell<Moving>>);

impl Glides {
    /// Called before the order changes, with everything where it still is.
    pub(crate) fn begin(&self, places: &Places) {
        if motion::reduced_motion() {
            return;
        }
        let mut moving = self.0.borrow_mut();
        moving.from = places
            .borrow()
            .iter()
            .filter(|(key, _)| key.starts_with("card:"))
            .map(|(key, place)| (key.clone(), place.origin))
            .collect();
        moving.since = Some(Instant::now());
    }

    /// True while something still slides.
    pub(crate) fn advance(&self, at: Instant) -> bool {
        let mut moving = self.0.borrow_mut();
        let over = moving
            .since
            .is_none_or(|since| at.saturating_duration_since(since) >= SLIDES);
        if over {
            *moving = Moving::default();
        }
        !over
    }

    /// How far from its place a thing is drawn now, and how much of it shows: a new one comes up.
    fn offset(&self, key: &str, place: Bounds<Pixels>) -> Point<Pixels> {
        let moving = self.0.borrow();
        let Some(since) = moving.since else {
            return Point::default();
        };
        let left = 1.0 - motion::ease_page(part(since, Duration::ZERO, SLIDES, Instant::now()));
        match moving.from.get(key) {
            Some(from) => (*from - place.origin) * left,
            None => point(px(0.0), px(8.0 * left)),
        }
    }
}

/// Remembers where `child` is, and draws it on its way there.
pub(crate) struct Glide {
    key: String,
    places: Places,
    glides: Glides,
    child: AnyElement,
}

pub(crate) fn glide(
    key: impl Into<String>,
    places: &Places,
    glides: &Glides,
    child: impl IntoElement,
) -> Glide {
    Glide {
        key: key.into(),
        places: places.clone(),
        glides: glides.clone(),
        child: child.into_any_element(),
    }
}

impl IntoElement for Glide {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Glide {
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
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let offset = self.glides.offset(&self.key, bounds);
        self.places.borrow_mut().insert(self.key.clone(), bounds);
        window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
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
        self.child.paint(window, cx);
    }
}

pub(crate) fn between(from: Bounds<Pixels>, to: Bounds<Pixels>, part: f32) -> Bounds<Pixels> {
    let mix = |a: Pixels, b: Pixels| a + (b - a) * part;
    Bounds::new(
        point(
            mix(from.origin.x, to.origin.x),
            mix(from.origin.y, to.origin.y),
        ),
        size(
            mix(from.size.width, to.size.width),
            mix(from.size.height, to.size.height),
        ),
    )
}

/// The way of a chip from an answer to its place on the sheet: up first, then down into it.
pub(crate) fn flight(from: Bounds<Pixels>, to: Bounds<Pixels>, part: f32) -> (Point<Pixels>, f32) {
    let t = motion::ease_fly(part);
    let start = from.origin + point(px(0.0), (from.size.height * 0.5 - px(14.0)).max(px(0.0)));
    let end = to.origin + point(px(8.0), px(6.0));
    let lift = (t * std::f32::consts::PI).sin() * 36.0;
    let at = point(
        start.x + (end.x - start.x) * t,
        start.y + (end.y - start.y) * t - px(lift),
    );
    // It goes into the sheet at the very end.
    (at, 1.0 - ((t - 0.72) / 0.28).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f32, y: f32, side: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(side), px(side)))
    }

    #[test]
    fn a_card_starts_where_it_was_and_ends_where_it_is() {
        let _guard = motion::MotionTestGuard::new();
        motion::set_qa_motion_override(Some(false));
        let places = Places::default();
        places
            .borrow_mut()
            .insert("card:a".into(), square(100.0, 40.0, 50.0));
        let glides = Glides::default();
        assert_eq!(
            glides.offset("card:a", square(300.0, 40.0, 50.0)).x,
            px(0.0)
        );
        glides.begin(&places);
        let first = glides.offset("card:a", square(300.0, 40.0, 50.0));
        assert!(first.x < px(-150.0), "{first:?}");
        assert!(glides.advance(Instant::now()));
        assert!(!glides.advance(Instant::now() + SLIDES));
        assert_eq!(
            glides.offset("card:a", square(300.0, 40.0, 50.0)).x,
            px(0.0)
        );
        motion::set_qa_motion_override(Some(true));
        glides.begin(&places);
        assert_eq!(glides.offset("card:a", square(0.0, 0.0, 50.0)).x, px(0.0));
    }

    #[test]
    fn a_chip_leaves_the_answer_and_vanishes_into_the_sheet() {
        let (from, to) = (square(10.0, 200.0, 40.0), square(700.0, 300.0, 200.0));
        assert_eq!(flight(from, to, 0.0).0.x, px(10.0));
        let (middle, shown) = flight(from, to, 0.35);
        assert!(middle.y < px(230.0) && shown > 0.9);
        let (end, gone) = flight(from, to, 1.0);
        assert_eq!((end.x, end.y), (px(708.0), px(306.0)));
        assert!(gone < 0.01);
    }
}
