//! The window of time the lanes show and the camera that moves it: the presets, the wheel, the
//! drag with its inertia, the flight to a pulse and the ruler (`R25`).

use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Days, Local, NaiveTime, TimeZone};

use super::history::{DAY, HOUR, MINUTE, Ms};
use crate::motion;

/// The closest and the furthest the time goes.
const CLOSEST: f64 = 12.0 * MINUTE as f64;
const FURTHEST: f64 = 16.0 * DAY as f64;
/// A label of the ruler needs this much room.
const LABEL_ROOM: f64 = 64.0;
/// The wheel and the drag reach their goal in about this long.
const FOLLOW: f64 = 0.070;
const INERTIA: f64 = 0.170;

/// The visible time, in milliseconds since the epoch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Span {
    pub(crate) from: f64,
    pub(crate) to: f64,
}

/// `Week`, `Day` and `Hour` (`N204`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Preset {
    Week,
    Day,
    Hour,
}

impl Preset {
    pub(crate) const ALL: [Self; 3] = [Self::Week, Self::Day, Self::Hour];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Week => "Week",
            Self::Day => "Day",
            Self::Hour => "Hour",
        }
    }

    pub(crate) fn span(self, now: Ms) -> Span {
        let length = match self {
            Self::Week => 7.3 * DAY as f64,
            Self::Day => DAY as f64,
            Self::Hour => 2.0 * HOUR as f64,
        };
        let to = now as f64 + length * 0.06;
        Span {
            from: to - length,
            to,
        }
    }

    /// The one a length of time is closest to.
    pub(crate) fn of(span: Span) -> Self {
        match span.length() {
            length if length > 4.0 * DAY as f64 => Self::Week,
            length if length > 6.0 * HOUR as f64 => Self::Day,
            _ => Self::Hour,
        }
    }
}

impl Span {
    pub(crate) fn length(self) -> f64 {
        self.to - self.from
    }

    pub(crate) fn centre(self) -> f64 {
        (self.from + self.to) * 0.5
    }

    fn around(centre: f64, length: f64) -> Self {
        Self {
            from: centre - length * 0.5,
            to: centre + length * 0.5,
        }
    }

    pub(crate) fn moved(self, by: f64) -> Self {
        Self {
            from: self.from + by,
            to: self.to + by,
        }
    }

    /// Kept where there is something to see: from a little before the first run to a little
    /// after now.
    pub(crate) fn kept(self, first: Ms, now: Ms) -> Self {
        let length = self.length().clamp(CLOSEST, FURTHEST);
        let mut kept = Self::around(self.centre(), length);
        let latest = now as f64 + length * 0.45;
        if kept.to > latest {
            kept = kept.moved(latest - kept.to);
        }
        let earliest = (first as f64 - length * 0.25).min(latest - length);
        if kept.from < earliest {
            kept = kept.moved(earliest - kept.from);
        }
        kept
    }

    /// Closer or further with the moment at `part` of the width in its place.
    pub(crate) fn zoomed(self, factor: f64, part: f64) -> Self {
        let length = (self.length() * factor).clamp(CLOSEST, FURTHEST);
        let held = self.from + self.length() * part;
        Self {
            from: held - length * part,
            to: held + length * (1.0 - part),
        }
    }

    /// A pulse in the middle, with room on both sides to see what is near it.
    pub(crate) fn of_pulse(start: Ms, end: Ms) -> Self {
        let length = ((end - start) as f64 * 2.4).max(75.0 * MINUTE as f64);
        Self::around((start + end) as f64 * 0.5 + length * 0.04, length)
    }

    /// Between two spans the time first moves away, slides and comes closer again: the pulse it
    /// left and the one it goes to are both on the way.
    fn between(self, to: Self, part: f32) -> Self {
        let part = f64::from(motion::ease_in_out_cubic(part));
        let middle = self
            .length()
            .max(to.length())
            .max((to.centre() - self.centre()).abs() * 1.25);
        let rest = 1.0 - part;
        let length = (rest * rest * self.length().ln()
            + 2.0 * part * rest * middle.ln()
            + part * part * to.length().ln())
        .exp();
        Self::around(self.centre() + (to.centre() - self.centre()) * part, length)
    }
}

#[derive(Debug, Clone, Copy)]
struct Flight {
    from: Span,
    to: Span,
    since: Instant,
    length: Duration,
}

/// Where the time is and where it is going.
#[derive(Debug, Clone)]
pub(crate) struct TimeCamera {
    pub(crate) span: Span,
    goal: Span,
    flight: Option<Flight>,
    /// Pixels a second the hand left it moving at.
    speed: f64,
    stepped: Option<Instant>,
}

impl TimeCamera {
    pub(crate) fn at(span: Span) -> Self {
        Self {
            span,
            goal: span,
            flight: None,
            speed: 0.0,
            stepped: None,
        }
    }

    /// Where it will rest.
    pub(crate) fn goal(&self) -> Span {
        self.goal
    }

    pub(crate) fn moving(&self) -> bool {
        self.flight.is_some()
            || self.speed.abs() > 20.0
            || (self.goal.from - self.span.from).abs() + (self.goal.to - self.span.to).abs()
                > self.goal.length() * 0.0005
    }

    pub(crate) fn fly(&mut self, to: Span, length: Duration, now: Instant) {
        self.speed = 0.0;
        self.goal = to;
        if motion::reduced_motion() || length.is_zero() {
            self.span = to;
            self.flight = None;
            return;
        }
        self.flight = Some(Flight {
            from: self.span,
            to,
            since: now,
            length,
        });
    }

    /// The hand holds it: the time is exactly where the pointer puts it.
    pub(crate) fn hold(&mut self, span: Span, speed: f64) {
        self.flight = None;
        self.span = span;
        self.goal = span;
        self.speed = speed;
        self.stepped = None;
    }

    /// The wheel moves the goal; the time follows it in a moment.
    pub(crate) fn follow(&mut self, goal: Span) {
        self.flight = None;
        self.speed = 0.0;
        self.goal = goal;
        if motion::reduced_motion() {
            self.span = goal;
        }
    }

    pub(crate) fn stop(&mut self) {
        self.speed = 0.0;
    }

    /// One frame. `width` is how many pixels the span takes. True while there is more to go.
    pub(crate) fn step(&mut self, at: Instant, width: f64, first: Ms, now: Ms) -> bool {
        let seconds = self
            .stepped
            .replace(at)
            .map_or(1.0 / 60.0, |last| {
                at.saturating_duration_since(last).as_secs_f64()
            })
            .min(0.064);
        if let Some(flight) = self.flight {
            let part = at.saturating_duration_since(flight.since).as_secs_f32()
                / flight.length.as_secs_f32();
            if part >= 1.0 {
                self.span = flight.to;
                self.flight = None;
            } else {
                self.span = flight.from.between(flight.to, part);
            }
        } else {
            if self.speed.abs() > 20.0 && !motion::reduced_motion() {
                let by = -self.speed * seconds * self.goal.length() / width.max(1.0);
                let kept = self.goal.moved(by).kept(first, now);
                self.goal = kept;
                self.speed *= (-seconds / INERTIA).exp();
            } else {
                self.speed = 0.0;
            }
            if self.moving() {
                let part = 1.0 - (-seconds / FOLLOW).exp();
                self.span = Span {
                    from: self.span.from + (self.goal.from - self.span.from) * part,
                    to: self.span.to + (self.goal.to - self.span.to) * part,
                };
            } else {
                self.span = self.goal;
            }
        }
        let moving = self.moving();
        if !moving {
            self.stepped = None;
        }
        moving
    }
}

// ------------------------------------------------------------------ clock and ruler

pub(crate) fn local(at: Ms) -> DateTime<Local> {
    Local
        .timestamp_millis_opt(at)
        .single()
        .unwrap_or_else(Local::now)
}

pub(crate) fn day_start(at: Ms) -> Ms {
    let day = local(at).date_naive();
    midnight(day, at)
}

pub(crate) fn midnight(day: chrono::NaiveDate, fallback: Ms) -> Ms {
    Local
        .from_local_datetime(&day.and_time(NaiveTime::MIN))
        .earliest()
        .map_or(fallback, |time| time.timestamp_millis())
}

/// The next midnight, on days of 23 and 25 hours too.
pub(crate) fn next_day(at: Ms) -> Ms {
    local(at)
        .date_naive()
        .checked_add_days(Days::new(1))
        .map_or(at + DAY, |day| midnight(day, at + DAY).max(at + HOUR))
}

pub(crate) fn clock(at: Ms) -> String {
    local(at).format("%H:%M").to_string()
}

pub(crate) fn clock_seconds(at: Ms) -> String {
    local(at).format("%H:%M:%S").to_string()
}

/// `today`, `yesterday`, `Fri 18`.
pub(crate) fn day_name(at: Ms, now: Ms) -> String {
    let (day, today) = (local(at).date_naive(), local(now).date_naive());
    if day == today {
        "today".into()
    } else if day.succ_opt() == Some(today) {
        "yesterday".into()
    } else {
        local(at).format("%a %-d").to_string()
    }
}

/// `14:32`, with the day when it is not today.
pub(crate) fn when(at: Ms, now: Ms) -> String {
    if day_start(at) == day_start(now) {
        clock(at)
    } else {
        format!("{} {}", day_name(at, now), clock(at))
    }
}

/// A stretch of time, with the day of each end when they are not the same.
pub(crate) fn between(from: Ms, to: Ms, now: Ms) -> String {
    if day_start(from) == day_start(to) {
        return format!("{} – {}", when(from, now), clock(to));
    }
    let day = |at| format!("{} {}", day_name(at, now), clock(at));
    format!("{} – {}", day(from), day(to))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tick {
    pub(crate) at: Ms,
    pub(crate) label: String,
    /// Midnight: where a day begins.
    pub(crate) day: bool,
}

/// The marks of the ruler for a span of `width` pixels.
pub(crate) fn ticks(span: Span, width: f32, now: Ms) -> Vec<Tick> {
    // A day without room for its quarters shows only its name.
    const STEPS: [Ms; 9] = [
        MINUTE,
        5 * MINUTE,
        10 * MINUTE,
        15 * MINUTE,
        30 * MINUTE,
        HOUR,
        2 * HOUR,
        3 * HOUR,
        6 * HOUR,
    ];
    let pixel = span.length() / f64::from(width.max(1.0));
    let step = STEPS
        .into_iter()
        .find(|step| *step as f64 / pixel >= LABEL_ROOM);
    let (from, to) = (span.from as Ms, span.to as Ms);
    let mut marks = Vec::new();
    let mut day = day_start(from);
    while day <= to {
        let next = next_day(day);
        if day >= from {
            marks.push(Tick {
                at: day,
                label: day_name(day, now),
                day: true,
            });
        }
        if let Some(step) = step {
            let mut at = day + step;
            while at < next && at <= to {
                if at >= from {
                    marks.push(Tick {
                        at,
                        label: clock(at),
                        day: false,
                    });
                }
                at += step;
            }
        }
        day = next;
    }
    marks
}

/// Even days have a slightly different ground, so a week reads as days.
pub(crate) fn shaded_day(at: Ms) -> bool {
    local(at).num_days_from_ce() % 2 == 0
}
