//! The two drawings of a quota: the ring at the top and the bar in a card. Both show what is left,
//! slide to a new number, and ask for no frame while they stand still.

use std::borrow::Cow;
use std::cell::Cell;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ContentMask, Corners, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Length, Pixels, Rgba, SharedString, Style, TransformationMatrix, Window,
    fill, point, px, radians, relative, size,
};
use ikore_core::terminals::CliBackend;

use super::face::{self, SLICES, Stroke, TRACK};
use crate::appearance::profiles::{self, Look};
use crate::theme;

/// Side of a ring. The row at the top is 44 px high.
pub(crate) const RING: f32 = 36.0;
/// Empty room around the drawing of a bar. The edge of a picture that turns takes a little of what
/// is next to it in the atlas; with this margin the edge is always outside the ring, where it is
/// not painted: half of `36 + 2 * 8` is more than half the diagonal of the ring.
const MARGIN: f32 = 8.0;
const SLIDE: Duration = Duration::from_millis(400);
const DRAIN: Duration = Duration::from_millis(700);
/// How much later the inner ring starts.
const STAGGER: Duration = Duration::from_millis(70);

/// Radius and thickness of a ring.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Band {
    id: &'static str,
    radius: f32,
    width: f32,
    blocks: usize,
}

const OUTER: Band = Band {
    id: "outer",
    radius: 15.9,
    width: 4.0,
    blocks: 12,
};
const INNER: Band = Band {
    id: "inner",
    radius: 10.3,
    width: 4.0,
    blocks: 8,
};
/// The only ring of an account with a single window.
const ONLY: Band = Band {
    id: "only",
    radius: 15.0,
    width: 5.6,
    blocks: 12,
};

impl Band {
    /// A length in pixels as a share of the ring, 0 to 100.
    fn share(self, length: f32) -> f32 {
        length / (std::f32::consts::TAU * self.radius) * 100.0
    }

    fn spot(self, at: f32) -> String {
        let (sin, cos) = (at / 100.0 * std::f32::consts::TAU).sin_cos();
        let centre = RING / 2.0;
        format!(
            "{:.3} {:.3}",
            centre + self.radius * sin,
            centre - self.radius * cos
        )
    }

    fn bow(self, from: f32, to: f32) -> String {
        format!(
            "M{}A{r} {r} 0 {} 1 {}",
            self.spot(from),
            u8::from(to - from > 50.0),
            self.spot(to),
            r = self.radius
        )
    }

    /// Where the line starts and ends for `percent`: its round ends stay inside the number.
    fn ends(self, percent: f32) -> (f32, f32) {
        if percent >= 99.9 {
            return (0.0, 100.0);
        }
        let cap = self.share(self.width / 2.0);
        let from = cap.min(percent / 2.0);
        (from, (percent - cap).max(from + 0.01))
    }

    /// `percent` of the ring as one drawing.
    fn line(self, stroke: Stroke, percent: f32) -> String {
        let (path, cap) = if stroke == Stroke::Blocks {
            let gap = self.share(2.1);
            let block = 100.0 / self.blocks as f32;
            // However little is left, the first block shows it.
            let least = gap / 2.0 + self.share(1.0);
            let mut path = String::new();
            for index in 0..self.blocks {
                let from = index as f32 * block + gap / 2.0;
                let to = ((index + 1) as f32 * block - gap / 2.0).min(least.max(percent));
                // Of the other blocks, less than a quarter does not show.
                if to - from > if index == 0 { 0.3 } else { block * 0.25 } {
                    path.push_str(&self.bow(from, to));
                }
            }
            (path, "butt")
        } else {
            let (from, to) = self.ends(percent);
            if to - from >= 99.9 {
                let r = self.radius;
                let top = RING / 2.0 - r;
                (
                    format!("M{} {top}a{r} {r} 0 1 1-.01 0z", RING / 2.0),
                    "round",
                )
            } else {
                (self.bow(from, to), "round")
            }
        };
        format!(
            r#"<path d="{path}" stroke="black" stroke-width="{}" stroke-linecap="{cap}"/>"#,
            self.width
        )
    }
}

/// The drawings behind `ring/...`, made on request and kept by the atlas: whole lines in steps of
/// half a percent, one slice of the spectrum in tenths, its round end, and the dashes of no reading.
pub(crate) fn load_asset(path: &str) -> Option<Cow<'static, [u8]>> {
    let mut parts = path.strip_prefix("ring/")?.strip_suffix(".svg")?.split('/');
    let markup = match (parts.next()?, parts.next(), parts.next()) {
        ("dashes", None, None) => {
            let step = 100.0 / 12.0;
            let dashes: String = (0..12)
                .map(|i| OUTER.bow(i as f32 * step + 1.6, (i + 1) as f32 * step - 1.6))
                .collect();
            format!(
                r#"<path d="{dashes}" stroke="black" stroke-width="2" stroke-linecap="round"/>"#
            )
        }
        ("clock", None, None) => concat!(
            r#"<g stroke="black" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">"#,
            r#"<circle cx="18" cy="18" r="4.7"/><path d="M18 15.6V18.2l1.7 1"/></g>"#
        )
        .to_owned(),
        (kind, Some(band), step) => {
            let band = [OUTER, INNER, ONLY]
                .into_iter()
                .find(|known| known.id == band)?;
            let step = step.map(str::parse::<u16>).transpose().ok()?;
            match (kind, step) {
                ("line", Some(half @ 1..=200)) => band.line(Stroke::Smooth, f32::from(half) / 2.0),
                ("blocks", Some(half @ 1..=200)) => {
                    band.line(Stroke::Blocks, f32::from(half) / 2.0)
                }
                ("slice", Some(tenth @ 1..=30)) => format!(
                    r#"<path d="{}" stroke="black" stroke-width="{}"/>"#,
                    band.bow(0.0, f32::from(tenth) / 10.0),
                    band.width
                ),
                ("cap", None) => format!(
                    r#"<circle cx="{c}" cy="{}" r="{}" fill="black"/>"#,
                    RING / 2.0 - band.radius,
                    band.width / 2.0,
                    c = RING / 2.0
                ),
                _ => return None,
            }
        }
        _ => return None,
    };
    // The clock stands still in the middle, so it needs no room around it.
    let margin = if path == "ring/clock.svg" {
        0.0
    } else {
        MARGIN
    };
    let side = RING + 2.0 * margin;
    Some(Cow::Owned(
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{side}" height="{side}" viewBox="{start} {start} {side} {side}" fill="none">{markup}</svg>"#,
            start = -margin,
        )
        .into_bytes(),
    ))
}

/// Numbers on their way to others.
#[derive(Debug, Clone, Default)]
struct Slide {
    shown: Vec<f32>,
    goal: Vec<f32>,
    from: Vec<f32>,
    started: Option<Instant>,
    lasts: Duration,
    stagger: Duration,
}

/// How a drawing comes to the first number it has: full, and then down to what is left.
#[derive(Debug, Clone, Copy)]
struct First {
    after: Duration,
    /// Nothing left also comes down. A window that turned has no number and does not.
    zeros: bool,
}

thread_local! {
    static FRAMES_ASKED: Cell<u64> = const { Cell::new(0) };
}

/// How many frames the rings and bars have asked for. At rest they ask for none.
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) fn frames_asked() -> u64 {
    FRAMES_ASKED.get()
}

impl Slide {
    fn go(&mut self, from: Vec<f32>, lasts: Duration, stagger: Duration, now: Instant) {
        self.from = from;
        self.started = Some(now);
        self.lasts = lasts;
        self.stagger = stagger;
    }

    /// The numbers to paint at `now`, and whether they are still moving.
    fn step(&mut self, goal: &[f32], now: Instant, still: bool, first: Option<First>) -> bool {
        let fresh = self.goal.is_empty();
        if still || (fresh && first.is_none()) || self.goal.len() != goal.len() && !fresh {
            self.shown = goal.to_vec();
            self.goal = goal.to_vec();
            self.started = None;
            return false;
        }
        if let (true, Some(first)) = (fresh, first) {
            self.goal = goal.to_vec();
            let full = goal
                .iter()
                .map(|goal| {
                    if *goal > 0.0 || first.zeros {
                        100.0
                    } else {
                        0.0
                    }
                })
                .collect();
            self.go(full, DRAIN, STAGGER, now + first.after);
        } else if self.goal != goal {
            self.goal = goal.to_vec();
            self.go(self.shown.clone(), SLIDE, Duration::ZERO, now);
        }
        let Some(started) = self.started else {
            self.shown.clone_from(&self.goal);
            return false;
        };
        let mut moving = false;
        self.shown = self
            .goal
            .iter()
            .enumerate()
            .map(|(index, goal)| {
                let gone = now
                    .duration_since(started)
                    .saturating_sub(self.stagger * index as u32);
                let part = (gone.as_secs_f32() / self.lasts.as_secs_f32()).min(1.0);
                moving |= part < 1.0;
                let from = self.from[index];
                from + (goal - from) * crate::motion::ease_in_out_cubic(part)
            })
            .collect();
        if !moving {
            self.started = None;
        }
        moving
    }
}

fn slide(
    id: Option<&GlobalElementId>,
    goal: &[f32],
    first: Option<First>,
    window: &mut Window,
) -> Vec<f32> {
    let Some(id) = id else {
        return goal.to_vec();
    };
    let now = Instant::now();
    window.with_element_state::<Slide, _>(id, |state, window| {
        let mut state = state.unwrap_or_default();
        let still = crate::motion::reduced_motion();
        if state.step(goal, now, still, first) {
            FRAMES_ASKED.set(FRAMES_ASKED.get() + 1);
            window.request_animation_frame();
        }
        (state.shown.clone(), state)
    })
}

/// The bars of a ring: outside, and inside when there are two.
pub(crate) struct Ring {
    id: ElementId,
    backend: CliBackend,
    /// What is left of each, 0 to 100. Empty when there is no reading.
    left: Vec<f32>,
    stale: bool,
    side: f32,
    first: bool,
    look: Look,
}

impl Ring {
    pub(crate) fn new(
        id: impl Into<SharedString>,
        backend: CliBackend,
        left: Vec<f32>,
        stale: bool,
    ) -> Self {
        Self {
            id: ElementId::Name(id.into()),
            backend,
            left,
            stale,
            side: RING,
            first: false,
            look: profiles::active(),
        }
    }

    /// These are the first numbers of this ring since the app opened.
    pub(crate) fn first(mut self, first: bool) -> Self {
        self.first = first;
        self
    }

    /// Drawn for another look than the one in use, in the preview of a profile.
    pub(crate) fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    /// Larger than in the app for the captures that compare the faces, smaller in a preview.
    pub(crate) fn side(mut self, side: f32) -> Self {
        self.side = side;
        self
    }
}

struct Brush<'a> {
    bounds: Bounds<Pixels>,
    look: Look,
    window: &'a mut Window,
    cx: &'a mut App,
}

impl Brush<'_> {
    fn svg(&mut self, path: String, turn: f32, color: Rgba) {
        let matrix = if turn == 0.0 {
            TransformationMatrix::unit()
        } else {
            let centre = self.bounds.center().scale(self.window.scale_factor());
            TransformationMatrix::unit()
                .translate(centre)
                .rotate(radians(turn / 100.0 * std::f32::consts::TAU))
                .translate(point(centre.x * -1.0, centre.y * -1.0))
        };
        let picture = self.bounds.dilate(self.bounds.size.width * (MARGIN / RING));
        let mask = ContentMask {
            bounds: self.bounds,
        };
        let cx = &mut *self.cx;
        self.window.with_content_mask(Some(mask), |window| {
            let _ = window.paint_svg(picture, path.into(), matrix, color.into(), cx);
        });
    }

    /// `percent` of a band in the provider's colours, `tone` of the way from the ground.
    fn band(&mut self, backend: CliBackend, band: Band, percent: f32, tone: f32) {
        if percent <= 0.0 {
            return;
        }
        // Half a percent is less than half a pixel, and keeps the number of drawings small.
        let half = ((percent * 2.0).round() as u16).clamp(1, 200);
        let percent = f32::from(half) / 2.0;
        let (look, ground) = (self.look, gpui::rgb(self.look.palette().canvas));
        let ink = |at: f32| theme::mix(face::ink(look, backend, at), ground, tone);
        let id = band.id;
        match face::stroke(backend) {
            Stroke::Smooth => self.svg(format!("ring/line/{id}/{half}.svg"), 0.0, ink(0.0)),
            Stroke::Blocks => self.svg(format!("ring/blocks/{id}/{half}.svg"), 0.0, ink(0.0)),
            Stroke::Spectrum => {
                let (from, to) = band.ends(percent);
                let full = to - from >= 99.9;
                if !full {
                    self.svg(format!("ring/cap/{id}.svg"), from, ink(from));
                    self.svg(format!("ring/cap/{id}.svg"), to, ink(to));
                }
                let slice = 100.0 / SLICES as f32;
                for index in 0..SLICES {
                    let start = from.max(index as f32 * slice);
                    let end = to.min((index + 1) as f32 * slice);
                    if end <= start {
                        continue;
                    }
                    // Each slice goes a little under the next, so no seam shows between them.
                    let end = if full { end + 0.35 } else { to.min(end + 0.35) };
                    let tenth = (((end - start) * 10.0).round() as u16).clamp(1, 30);
                    let color = ink((start + end) / 2.0);
                    self.svg(format!("ring/slice/{id}/{tenth}.svg"), start, color);
                }
            }
        }
    }
}

impl IntoElement for Ring {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Ring {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let side = px(self.side);
        let style = Style {
            size: size(side.into(), side.into()),
            flex_shrink: 0.0,
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let first = self.first.then_some(First {
            after: Duration::ZERO,
            zeros: false,
        });
        let shown = slide(id, &self.left, first, window);
        let backend = self.backend;
        let look = self.look;
        let mut brush = Brush {
            bounds,
            look,
            window,
            cx,
        };
        if shown.is_empty() {
            let color = theme::mix(
                face::ink(look, backend, 0.0),
                gpui::rgb(look.palette().canvas),
                0.62,
            );
            brush.svg("ring/dashes.svg".into(), 0.0, color);
            return;
        }
        let bands: &[Band] = if shown.len() == 1 {
            &[ONLY]
        } else {
            &[OUTER, INNER]
        };
        for (index, (band, left)) in bands.iter().zip(shown).enumerate() {
            let tone = if index == 0 {
                1.0
            } else {
                face::inner_tone(look.mode)
            };
            let tone = if self.stale { tone * 0.5 } else { tone };
            brush.band(backend, *band, 100.0, TRACK);
            brush.band(backend, *band, left, tone);
        }
    }
}

/// A straight bar with the same face as the ring.
pub(crate) struct Line {
    id: ElementId,
    backend: CliBackend,
    left: f32,
    tone: f32,
    height: f32,
    first: Option<First>,
}

impl Line {
    pub(crate) fn new(id: impl Into<SharedString>, backend: CliBackend, left: f32) -> Self {
        Self {
            id: ElementId::Name(id.into()),
            backend,
            left,
            tone: 1.0,
            height: 6.0,
            first: None,
        }
    }

    /// When it appears, it starts full and, a moment `after`, comes down to what is left.
    pub(crate) fn comes_down(mut self, after: Option<Duration>) -> Self {
        self.first = after.map(|after| First { after, zeros: true });
        self
    }

    /// The bar of a row that comes after the main ones.
    pub(crate) fn slim(mut self) -> Self {
        self.height = 4.0;
        self.tone = 0.8;
        self
    }

    pub(crate) fn faded(mut self, faded: bool) -> Self {
        if faded {
            self.tone *= 0.45;
        }
        self
    }

    fn part(&self, bounds: Bounds<Pixels>, percent: f32, tone: f32, window: &mut Window) {
        let whole = f32::from(bounds.size.width);
        let width = whole * percent / 100.0;
        if width <= 0.0 {
            return;
        }
        let ground = theme::surface_raised();
        let look = profiles::active();
        let ink = |at: f32| theme::mix(face::ink(look, self.backend, at), ground, tone);
        let radius = px(self.height / 2.0);
        let mut quad = |x: f32, w: f32, color: Rgba, corners: Corners<Pixels>| {
            let area = Bounds {
                origin: point(bounds.origin.x + px(x), bounds.origin.y),
                size: size(px(w), bounds.size.height),
            };
            window.paint_quad(fill(area, color).corner_radii(corners));
        };
        match face::stroke(self.backend) {
            Stroke::Smooth => {
                let w = width.max(self.height.min(whole));
                quad(0.0, w, ink(0.0), Corners::all(radius));
            }
            Stroke::Blocks => {
                let cell = whole / 20.0;
                for index in 0..20 {
                    let x = index as f32 * cell;
                    let w = (cell - 2.0).min(width - x);
                    if w > 0.5 {
                        quad(x, w, ink(0.0), Corners::default());
                    }
                }
            }
            Stroke::Spectrum => {
                // The colours belong to the place on the bar, as on the ring.
                let width = width.max(self.height.min(whole));
                let slice = whole / SLICES as f32;
                let count = (width / slice).ceil().max(1.0) as usize;
                for index in 0..count {
                    let x = index as f32 * slice;
                    // Under the next one, so no seam shows. The first holds the round start.
                    let w = (slice + 1.0).min(width - x);
                    let mut corners = Corners::default();
                    if index == 0 {
                        (corners.top_left, corners.bottom_left) = (radius, radius);
                    }
                    if index + 1 == count {
                        (corners.top_right, corners.bottom_right) = (radius, radius);
                    }
                    quad(
                        x,
                        w,
                        ink((index as f32 + 0.5) * 100.0 / SLICES as f32),
                        corners,
                    );
                }
            }
        }
    }
}

impl IntoElement for Line {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Line {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            flex_grow: 1.0,
            ..Style::default()
        };
        style.size.width = Length::Definite(relative(1.0));
        style.size.height = px(self.height).into();
        style.min_size.width = px(0.0).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) {
        let shown = slide(id, &[self.left], self.first, window)[0];
        self.part(bounds, 100.0, 0.18, window);
        self.part(bounds, shown, self.tone, window);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn the_first_number_comes_down_from_full_and_a_new_one_slides() {
        let start = Instant::now();
        let ms = |ms| start + Duration::from_millis(ms);
        let first = |zeros| {
            Some(First {
                after: Duration::from_millis(100),
                zeros,
            })
        };
        let mut slide = Slide::default();
        assert!(slide.step(&[72.0, 41.0], ms(0), false, first(false)));
        assert_eq!(slide.shown, [100.0, 100.0]);
        assert!(slide.step(&[72.0, 41.0], ms(90), false, None));
        assert_eq!(slide.shown, [100.0, 100.0], "it waits for its turn");
        assert!(
            slide.step(&[72.0, 41.0], ms(840), false, None),
            "the inner one is late"
        );
        assert_eq!(slide.shown[0], 72.0);
        assert!(!slide.step(&[72.0, 41.0], ms(871), false, None));
        // The same numbers again ask for nothing, whoever asks for a first time.
        assert!(!slide.step(&[72.0, 41.0], ms(900), false, first(false)));
        assert_eq!(slide.shown, [72.0, 41.0]);

        assert!(slide.step(&[72.0, 31.0], ms(1_000), false, None));
        assert!(slide.step(&[72.0, 31.0], ms(1_200), false, None));
        assert_eq!(slide.shown, [72.0, 36.0], "half way, after 200 of 400 ms");
        assert!(!slide.step(&[72.0, 31.0], ms(1_400), false, None));
        // Another number of rings is just there.
        assert!(!slide.step(&[72.0], ms(1_500), false, None));
        assert_eq!(slide.shown, [72.0]);

        // Without a first time, and with reduced motion, so is the first number.
        let mut plain = Slide::default();
        assert!(!plain.step(&[10.0], ms(0), false, None));
        assert!(!Slide::default().step(&[10.0], ms(0), true, first(true)));
        // Nothing left: a limit that was reached comes down, a window that turned does not.
        for (zeros, from) in [(true, 100.0), (false, 0.0)] {
            let mut slide = Slide::default();
            slide.step(&[10.0, 0.0], ms(0), false, first(zeros));
            assert_eq!(slide.shown, [100.0, from]);
        }
    }

    #[gpui::test]
    fn every_drawing_of_a_ring_exists_and_stays_in_its_square(cx: &mut gpui::TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        // How much ink there is, and how much of it touches the edge of the picture.
        let ink = |path: &str| {
            let svg = load_asset(path).unwrap_or_else(|| panic!("{path} has no drawing"));
            let svg = String::from_utf8(svg.into_owned()).expect("an svg is text");
            let svg = svg.replacen(
                r#"width="52" height="52""#,
                r#"width="208" height="208""#,
                1,
            );
            let image = gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes())
                .to_image_data(renderer.clone())
                .expect("the drawing renders");
            let side = usize::try_from(image.size(0).width.0).expect("a picture has a width");
            let pixels = image.as_bytes(0).expect("a picture has pixels");
            let alpha: Vec<u64> = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| u64::from(pixel[3]))
                .collect();
            let edge: u64 = alpha
                .iter()
                .enumerate()
                .filter(|(at, _)| {
                    let (x, y) = (at % side, at / side);
                    x == 0 || y == 0 || x == side - 1 || y == side - 1
                })
                .map(|(_, alpha)| alpha)
                .sum();
            (alpha.iter().sum::<u64>(), edge)
        };
        for band in [OUTER, INNER, ONLY] {
            for kind in ["line", "blocks"] {
                let mut last = 0;
                for half in [1, 2, 20, 60, 100, 140, 199, 200] {
                    let (now, edge) = ink(&format!("ring/{kind}/{}/{half}.svg", band.id));
                    // The first steps are all the round end of the line, a shade apart.
                    assert!(
                        now * 100 >= last * 97,
                        "{kind} {} shrinks at {half}",
                        band.id
                    );
                    assert!(now > 0, "{kind} {} is blank at {half}", band.id);
                    assert_eq!(edge, 0, "{kind} {} touches its edge at {half}", band.id);
                    last = now;
                }
            }
            for part in ["cap", "slice"] {
                let step = if part == "slice" { "/24" } else { "" };
                let (now, edge) = ink(&format!("ring/{part}/{}{step}.svg", band.id));
                assert!(now > 0 && edge == 0, "{part} of {}", band.id);
            }
        }
        assert!(ink("ring/dashes.svg").0 > 0);
        assert!(ink("ring/clock.svg").0 > 0);
        for stray in [
            "ring/line/outer/0.svg",
            "ring/line/outer/201.svg",
            "ring/line/other/20.svg",
            "ring/line/outer.svg",
            "ring/slice/outer/31.svg",
            "ring/nothing.svg",
            "ring/clock.png",
        ] {
            assert!(load_asset(stray).is_none(), "{stray}");
        }
    }
}
