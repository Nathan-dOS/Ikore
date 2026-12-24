//! The camera of the Sky (`R13`, `N199`): the smooth way from one place to another that goes up,
//! slides and comes down (van Wijk and Nuij, 2003), the pull of the wheel and the slide of a drag
//! that was let go.

use std::time::{Duration, Instant};

use crate::motion;
use crate::pipelines_v4::world::Point2;

/// What the camera has in the middle, and how large the Sky is seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Camera {
    pub(crate) at: Point2,
    pub(crate) k: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            at: [0.0, 0.0],
            k: 0.3,
        }
    }
}

/// As close as a camera comes.
pub(crate) const CLOSEST: f32 = 16.0;

impl Camera {
    /// The scale a Sky of this size fits a screen of that one with.
    pub(crate) fn fit(size: Point2, screen: Point2) -> f32 {
        let k = (screen[0] / (size[0] * 1.03)).min(screen[1] / (size[1] * 1.03));
        if k.is_finite() && k > 0.0 { k } else { 0.3 }
    }

    /// The whole Sky.
    pub(crate) fn whole(size: Point2, screen: Point2) -> Self {
        Self {
            at: [size[0] * 0.5, size[1] * 0.5],
            k: Self::fit(size, screen),
        }
    }

    pub(crate) fn to_screen(self, [x, y]: Point2, screen: Point2) -> Point2 {
        [
            (x - self.at[0]) * self.k + screen[0] * 0.5,
            (y - self.at[1]) * self.k + screen[1] * 0.5,
        ]
    }

    pub(crate) fn to_sky(self, [x, y]: Point2, screen: Point2) -> Point2 {
        [
            (x - screen[0] * 0.5) / self.k + self.at[0],
            (y - screen[1] * 0.5) / self.k + self.at[1],
        ]
    }

    /// The same camera at another scale, with what is under `anchor` still under it.
    fn at_scale(self, k: f32, anchor: Point2, screen: Point2) -> Self {
        let held = self.to_sky(anchor, screen);
        Self {
            at: [
                held[0] - (anchor[0] - screen[0] * 0.5) / k,
                held[1] - (anchor[1] - screen[1] * 0.5) / k,
            ],
            k,
        }
    }
}

/// The smooth path between two views, each a middle and a width. Lengths are in `f64`: the way
/// from a whole galaxy to a Star divides by numbers that are too close for less.
#[derive(Debug, Clone, Copy)]
struct Path {
    from: [f64; 3],
    to: [f64; 3],
    /// How long the way feels, whatever its length.
    length: f64,
    bend: f64,
    away: f64,
}

/// How much the path prefers to go up instead of far.
const RHO: f64 = std::f64::consts::SQRT_2;

impl Path {
    fn new(from: [f64; 3], to: [f64; 3]) -> Self {
        let away = (to[0] - from[0]).hypot(to[1] - from[1]);
        let (w0, w1) = (from[2], to[2]);
        // The same place at another height: only up or down.
        if away < 1e-6 * w0.max(w1) {
            return Self {
                from,
                to,
                length: (w1 / w0).ln().abs() / RHO,
                bend: 0.0,
                away: 0.0,
            };
        }
        let rho2 = RHO * RHO;
        let side = |w: f64, sign: f64| {
            let b =
                (w1 * w1 - w0 * w0 + sign * rho2 * rho2 * away * away) / (2.0 * w * rho2 * away);
            -b.asinh()
        };
        let (r0, r1) = (side(w0, 1.0), side(w1, -1.0));
        Self {
            from,
            to,
            length: (r1 - r0) / RHO,
            bend: r0,
            away,
        }
    }

    fn at(&self, part: f64) -> [f64; 3] {
        if part >= 1.0 {
            return self.to;
        }
        let [x0, y0, w0] = self.from;
        let [x1, y1, w1] = self.to;
        if self.away == 0.0 {
            return [
                x0 + (x1 - x0) * part,
                y0 + (y1 - y0) * part,
                w0 * (w1 / w0).powf(part),
            ];
        }
        let s = part * self.length;
        let cosh = self.bend.cosh();
        let along =
            w0 / (RHO * RHO * self.away) * (cosh * (RHO * s + self.bend).tanh() - self.bend.sinh());
        [
            x0 + (x1 - x0) * along,
            y0 + (y1 - y0) * along,
            w0 * cosh / (RHO * s + self.bend).cosh(),
        ]
    }
}

/// How a trip takes its time: so much for each unit of the way, never under nor over.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pace {
    pub(crate) per_unit: f32,
    pub(crate) least: u64,
    pub(crate) most: u64,
}

impl Pace {
    /// To a note (`5.3`).
    pub(crate) const FOCUS: Self = Self::new(480.0, 650, 1_500);
    /// From one note to another it is tied to.
    pub(crate) const HOP: Self = Self::new(480.0, 520, 1_500);
    pub(crate) const BACK: Self = Self::new(430.0, 560, 1_300);
    pub(crate) const REGION: Self = Self::new(450.0, 560, 1_300);
    pub(crate) const READING: Self = Self::new(450.0, 600, 1_300);
    pub(crate) const WHOLE: Self = Self::new(430.0, 560, 1_200);
    /// From one galaxy to another.
    pub(crate) const TRAVEL: Self = Self::new(560.0, 1_100, 2_000);

    const fn new(per_unit: f32, least: u64, most: u64) -> Self {
        Self {
            per_unit,
            least,
            most,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Flight {
    path: Path,
    to: Camera,
    since: Instant,
    pub(crate) length: Duration,
}

impl Flight {
    pub(crate) fn new(from: Camera, to: Camera, screen: Point2, pace: Pace, at: Instant) -> Self {
        let view = |camera: Camera| {
            [
                f64::from(camera.at[0]),
                f64::from(camera.at[1]),
                f64::from(screen[0].max(1.0) / camera.k),
            ]
        };
        let path = Path::new(view(from), view(to));
        let length = (path.length * f64::from(pace.per_unit)) as u64;
        Self {
            path,
            to,
            since: at,
            length: if motion::reduced_motion() {
                Duration::ZERO
            } else {
                Duration::from_millis(length.clamp(pace.least, pace.most))
            },
        }
    }

    pub(crate) fn goal(&self) -> Camera {
        self.to
    }

    fn part(&self, at: Instant) -> f32 {
        if self.length.is_zero() {
            return 1.0;
        }
        let passed = at.saturating_duration_since(self.since).as_secs_f32();
        (passed / self.length.as_secs_f32()).clamp(0.0, 1.0)
    }

    /// Where the camera is, and whether it got there.
    fn sample(&self, at: Instant, screen: Point2) -> (Camera, bool) {
        let part = self.part(at);
        if part >= 1.0 {
            return (self.to, true);
        }
        let [x, y, width] = self.path.at(f64::from(motion::ease_in_out_cubic(part)));
        let camera = Camera {
            at: [x as f32, y as f32],
            k: (f64::from(screen[0].max(1.0)) / width) as f32,
        };
        (camera, false)
    }
}

/// The wheel asked for another scale, and the camera follows it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pull {
    k: f32,
    anchor: Point2,
}

/// The camera and what moves it. Only one thing does at a time.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Pilot {
    pub(crate) camera: Camera,
    pub(crate) flight: Option<Flight>,
    pull: Option<Pull>,
    /// Pixels a millisecond, after a drag that was let go.
    slide: Option<Point2>,
    stepped: Option<Instant>,
}

impl Pilot {
    pub(crate) fn hold(&mut self, camera: Camera) {
        self.camera = camera;
        self.still();
    }

    /// Whatever was moving it stops.
    pub(crate) fn still(&mut self) {
        self.flight = None;
        self.pull = None;
        self.slide = None;
    }

    pub(crate) fn fly(&mut self, to: Camera, screen: Point2, pace: Pace, at: Instant) {
        self.still();
        let flight = Flight::new(self.camera, to, screen, pace, at);
        if flight.length.is_zero() {
            self.camera = to;
        } else {
            self.flight = Some(flight);
        }
    }

    /// Closer or farther, around a point of the screen.
    pub(crate) fn zoom(&mut self, factor: f32, anchor: Point2, screen: Point2, least: f32) {
        self.flight = None;
        self.slide = None;
        let from = self.pull.map_or(self.camera.k, |pull| pull.k);
        let k = (from * factor).clamp(least, CLOSEST);
        if motion::reduced_motion() {
            self.camera = self.camera.at_scale(k, anchor, screen);
            self.pull = None;
        } else {
            self.pull = Some(Pull { k, anchor });
        }
    }

    pub(crate) fn push(&mut self, [x, y]: Point2) {
        self.camera.at[0] -= x / self.camera.k;
        self.camera.at[1] -= y / self.camera.k;
    }

    pub(crate) fn let_go(&mut self, speed: Point2) {
        self.slide = (!motion::reduced_motion()).then_some(speed);
    }

    pub(crate) fn moving(&self) -> bool {
        self.flight.is_some() || self.pull.is_some() || self.slide.is_some()
    }

    /// The same view and the same way, seen from another place.
    pub(crate) fn shift(&mut self, [x, y]: Point2) {
        let move_by = |at: &mut Point2| *at = [at[0] + x, at[1] + y];
        move_by(&mut self.camera.at);
        if let Some(flight) = &mut self.flight {
            move_by(&mut flight.to.at);
            for end in [&mut flight.path.from, &mut flight.path.to] {
                end[0] += f64::from(x);
                end[1] += f64::from(y);
            }
        }
    }

    /// The scale it is going to.
    pub(crate) fn goal(&self) -> Camera {
        match (self.flight, self.pull) {
            (Some(flight), _) => flight.goal(),
            (None, Some(pull)) => Camera {
                k: pull.k,
                ..self.camera
            },
            _ => self.camera,
        }
    }

    /// One frame. Returns whether a flight just landed.
    pub(crate) fn step(&mut self, at: Instant, screen: Point2) -> bool {
        let passed = self.stepped.replace(at).map_or(16.0, |before| {
            let passed = at.saturating_duration_since(before).as_secs_f32() * 1_000.0;
            passed.clamp(1.0, 100.0)
        });
        let mut landed = false;
        if let Some(flight) = self.flight {
            let (camera, done) = flight.sample(at, screen);
            self.camera = camera;
            if done {
                self.flight = None;
                landed = true;
            }
        }
        if let Some(pull) = self.pull {
            let part = 1.0 - (-passed / 65.0).exp();
            let mut k = self.camera.k + (pull.k - self.camera.k) * part;
            if (pull.k - k).abs() < pull.k * 0.002 {
                k = pull.k;
                self.pull = None;
            }
            self.camera = self.camera.at_scale(k, pull.anchor, screen);
        }
        if let Some([x, y]) = &mut self.slide {
            self.camera.at[0] -= *x * passed / self.camera.k;
            self.camera.at[1] -= *y * passed / self.camera.k;
            let slower = (-passed / 160.0).exp();
            (*x, *y) = (*x * slower, *y * slower);
            if x.hypot(*y) < 0.02 {
                self.slide = None;
            }
        }
        landed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::MotionTestGuard;

    const SCREEN: Point2 = [1_000.0, 700.0];

    fn moving() -> MotionTestGuard {
        let guard = MotionTestGuard::new();
        motion::set_qa_motion_override(Some(false));
        guard
    }

    fn camera(x: f32, y: f32, k: f32) -> Camera {
        Camera { at: [x, y], k }
    }

    #[test]
    fn a_flight_begins_and_ends_exactly_where_it_was_asked() {
        let _motion = moving();
        let at = Instant::now();
        let (from, to) = (camera(2_000.0, 1_300.0, 0.25), camera(310.5, 742.25, 13.0));
        let mut pilot = Pilot::default();
        pilot.hold(from);
        pilot.fly(to, SCREEN, Pace::FOCUS, at);
        let length = pilot.flight.unwrap().length;
        assert!((650..=1_500).contains(&(length.as_millis() as u64)));
        assert!(!pilot.step(at, SCREEN));
        assert!((pilot.camera.k - from.k).abs() < 1e-4, "{:?}", pilot.camera);
        assert!(pilot.step(at + length, SCREEN));
        // Not almost: `Esc` brings the developer back to the very place (`N192`).
        assert_eq!(pilot.camera, to);
        assert!(!pilot.moving());
    }

    #[test]
    fn a_long_way_goes_up_first_and_a_short_one_does_not() {
        let _motion = moving();
        let at = Instant::now();
        let highest = |to: Camera| {
            let mut pilot = Pilot::default();
            pilot.hold(camera(500.0, 500.0, 6.0));
            pilot.fly(to, SCREEN, Pace::HOP, at);
            let length = pilot.flight.unwrap().length;
            (1..20)
                .map(|step| {
                    pilot.step(at + length * step / 20, SCREEN);
                    pilot.camera.k
                })
                .fold(f32::MAX, f32::min)
        };
        assert!(
            highest(camera(3_500.0, 2_000.0, 6.0)) < 1.0,
            "it slid along"
        );
        assert!(highest(camera(520.0, 500.0, 6.0)) > 5.0, "it jumped");
    }

    #[test]
    fn going_straight_in_never_leaves_the_place() {
        let _motion = moving();
        let at = Instant::now();
        let mut pilot = Pilot::default();
        pilot.hold(camera(500.0, 500.0, 0.4));
        pilot.fly(camera(500.0, 500.0, 12.0), SCREEN, Pace::FOCUS, at);
        let length = pilot.flight.unwrap().length;
        let mut before = 0.0;
        for step in 1..=20 {
            pilot.step(at + length * step / 20, SCREEN);
            assert_eq!(pilot.camera.at, [500.0, 500.0]);
            assert!(pilot.camera.k > before, "it went back on the way in");
            before = pilot.camera.k;
        }
    }

    #[test]
    fn a_way_seen_from_another_place_is_the_same_way() {
        let _motion = moving();
        let at = Instant::now();
        let mut here = Pilot::default();
        here.hold(camera(500.0, 500.0, 0.3));
        here.fly(camera(7_400.0, -900.0, 0.4), SCREEN, Pace::TRAVEL, at);
        let mut there = here;
        there.shift([-7_000.0, 1_500.0]);
        let half = at + here.flight.unwrap().length / 2;
        here.step(half, SCREEN);
        there.step(half, SCREEN);
        assert!((here.camera.k - there.camera.k).abs() < 1e-5);
        assert!((here.camera.at[0] - 7_000.0 - there.camera.at[0]).abs() < 0.05);
        assert!((here.camera.at[1] + 1_500.0 - there.camera.at[1]).abs() < 0.05);
    }

    #[test]
    fn the_wheel_keeps_what_is_under_the_pointer() {
        let _motion = moving();
        let mut pilot = Pilot::default();
        pilot.hold(camera(900.0, 600.0, 0.5));
        let pointer = [220.0, 130.0];
        let held = pilot.camera.to_sky(pointer, SCREEN);
        pilot.zoom(3.0, pointer, SCREEN, 0.1);
        let mut at = Instant::now();
        for _ in 0..80 {
            at += Duration::from_millis(16);
            pilot.step(at, SCREEN);
            let now = pilot.camera.to_sky(pointer, SCREEN);
            assert!((now[0] - held[0]).abs() < 0.05 && (now[1] - held[1]).abs() < 0.05);
        }
        assert!((pilot.camera.k - 1.5).abs() < 1e-4);
        assert!(!pilot.moving());
        pilot.zoom(1_000.0, pointer, SCREEN, 0.1);
        assert_eq!(pilot.goal().k, CLOSEST);
    }

    #[test]
    fn with_reduced_motion_the_camera_is_there_at_once() {
        let _motion = moving();
        motion::set_qa_motion_override(Some(true));
        let mut pilot = Pilot::default();
        let to = camera(10.0, 20.0, 4.0);
        pilot.fly(to, SCREEN, Pace::FOCUS, Instant::now());
        assert_eq!(pilot.camera, to);
        pilot.let_go([2.0, 0.0]);
        assert!(!pilot.moving());
    }
}
