//! The replay (`N202`): one clock that the map, the trace, the drawing, the history and the
//! panel all read. It only looks back: it rebuilds what happened and starts nothing (`R27`).

use std::time::{Duration, Instant};

use super::history::{MINUTE, Moment, MomentKind, Ms, Pulse, Pulses, State};
use super::lanes::{alive, ink_of};
use super::pen::Pen;
use crate::motion;
use crate::pipelines_v4::thumb::faded;
use crate::pipelines_v4::world::{Point2, Rect};
use crate::theme;

/// Moments closer than this to the one on screen are the same one.
const SAME: Ms = 500;
/// Room on both sides of the bar, for the cursor at its ends.
const SIDE: f32 = 6.0;
const ROWS_TOP: f32 = 17.0;
pub(crate) const BAR_HEIGHT: f32 = 44.0;

/// How long a whole pulse takes to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Speed {
    Slow,
    #[default]
    Normal,
    Fast,
}

impl Speed {
    pub(crate) const ALL: [Self; 3] = [Self::Slow, Self::Normal, Self::Fast];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Slow => "slow",
            Self::Normal => "normal",
            Self::Fast => "fast",
        }
    }

    pub(crate) fn length(self) -> Duration {
        Duration::from_secs(match self {
            Self::Slow => 42,
            Self::Normal => 20,
            Self::Fast => 8,
        })
    }
}

/// The one clock of the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Replay {
    /// The moment shown, while it is not live.
    at: f64,
    pub(crate) playing: bool,
    pub(crate) speed: Speed,
    /// It follows what happens now.
    pub(crate) live: bool,
    ticked: Option<Instant>,
}

impl Default for Replay {
    fn default() -> Self {
        Self {
            at: 0.0,
            playing: false,
            speed: Speed::default(),
            live: true,
            ticked: None,
        }
    }
}

impl Replay {
    /// What a pulse opens at: live while it goes on, and its end after that.
    pub(crate) fn open(&mut self, pulse: &Pulse) {
        self.playing = false;
        self.ticked = None;
        self.live = pulse.end.is_none();
        self.at = pulse.end.unwrap_or(pulse.start) as f64;
    }

    /// The moment everything on screen shows.
    pub(crate) fn at(&self, now: Ms) -> Ms {
        if self.live { now } else { self.at as Ms }
    }

    pub(crate) fn seek(&mut self, at: Ms, pulse: &Pulse, now: Ms) {
        self.live = false;
        self.playing = false;
        self.ticked = None;
        self.at = at.clamp(pulse.start, pulse.end.unwrap_or(now)) as f64;
    }

    pub(crate) fn follow(&mut self) {
        self.live = true;
        self.playing = false;
        self.ticked = None;
    }

    /// Plays from where it is, or from the start when it is at the end.
    pub(crate) fn toggle(&mut self, pulse: &Pulse, now: Ms) {
        if self.playing {
            self.playing = false;
            self.ticked = None;
            return;
        }
        let end = pulse.end.unwrap_or(now);
        if self.live || self.at as Ms >= end - SAME {
            self.at = pulse.start as f64;
        }
        self.live = false;
        self.playing = true;
        self.ticked = None;
    }

    /// One frame. Returns the stretch of time that passed, for the comets.
    pub(crate) fn step(&mut self, pulse: &Pulse, at: Instant, now: Ms) -> Option<(Ms, Ms)> {
        if !self.playing {
            return None;
        }
        let before = self.at;
        let passed = self
            .ticked
            .replace(at)
            .map_or(Duration::ZERO, |last| at.saturating_duration_since(last));
        let end = pulse.end.unwrap_or(now);
        let pace = (end - pulse.start) as f64 / self.speed.length().as_secs_f64();
        self.at += passed.as_secs_f64().min(1.0) * pace;
        if self.at >= end as f64 {
            self.at = end as f64;
            self.playing = false;
            self.ticked = None;
            self.live = pulse.end.is_none();
        }
        Some((before as Ms, self.at as Ms))
    }

    /// The moment before or after the one on screen.
    pub(crate) fn beside(&self, story: &[Moment], pulse: &Pulse, now: Ms, forward: bool) -> Ms {
        let at = self.at(now);
        let end = pulse.end.unwrap_or(now);
        let mut moments = story.iter().map(|moment| moment.at).filter(|at| *at <= end);
        if forward {
            moments.find(|moment| *moment > at + SAME).unwrap_or(end)
        } else {
            moments
                .rfind(|moment| *moment < at - SAME)
                .unwrap_or(pulse.start)
        }
    }
}

// ------------------------------------------------------------------ the bar

fn ends(pulse: &Pulse, now: Ms) -> (Ms, Ms) {
    (
        pulse.start,
        pulse.end.unwrap_or(now).max(pulse.start + MINUTE),
    )
}

pub(crate) fn bar_x(pulse: &Pulse, now: Ms, width: f32, at: Ms) -> f32 {
    let (start, end) = ends(pulse, now);
    let part = (at - start) as f64 / (end - start) as f64;
    SIDE + part as f32 * (width - SIDE * 2.0)
}

pub(crate) fn bar_time(pulse: &Pulse, now: Ms, width: f32, x: f32) -> Ms {
    let (start, end) = ends(pulse, now);
    let part = f64::from((x - SIDE) / (width - SIDE * 2.0)).clamp(0.0, 1.0);
    start + (part * (end - start) as f64) as Ms
}

/// Which row of the bar each run is on: two that overlap never share one.
pub(crate) fn bar_rows(pulses: &Pulses, pulse: &Pulse, now: Ms) -> Vec<usize> {
    let mut free: Vec<Ms> = Vec::new();
    pulse
        .runs
        .iter()
        .map(|run| {
            let run = &pulses.runs[*run];
            let (start, end) = (run.data.start_ms, run.end_or(now));
            let row = free
                .iter()
                .position(|until| *until < start)
                .unwrap_or(free.len());
            if row == free.len() {
                free.push(end);
            } else {
                free[row] = end;
            }
            row
        })
        .collect()
}

pub(crate) struct Bar<'a> {
    pub(crate) pulses: &'a Pulses,
    pub(crate) pulse: &'a Pulse,
    pub(crate) story: &'a [Moment],
    pub(crate) now: Ms,
    pub(crate) at: Ms,
    /// The run open, lit among the others.
    pub(crate) open: Option<usize>,
    /// Where the pointer is.
    pub(crate) pointer: Option<f32>,
    pub(crate) beat: f32,
}

/// Blocks for the runs, marks for what mattered and the cursor of the moment on screen.
pub(crate) fn paint_bar(pen: &mut Pen<'_>, width: f32, bar: &Bar<'_>) {
    let x = |at: Ms| bar_x(bar.pulse, bar.now, width, at);
    let rows = bar_rows(bar.pulses, bar.pulse, bar.now);
    let count = rows.iter().max().map_or(1, |row| row + 1);
    let height = if count > 2 { 4.0 } else { 6.0 };
    let area = Rect::new(0.0, 0.0, width, BAR_HEIGHT);
    pen.layer(area, |pen| {
        pen.fill(
            Rect::new(SIDE, ROWS_TOP - 4.0, width - SIDE * 2.0, 1.0),
            theme::border(),
        );
        for (index, row) in bar.pulse.runs.iter().zip(&rows) {
            let run = &bar.pulses.runs[*index];
            let from = x(run.data.start_ms);
            let to = x(run.end_or(bar.now)).max(from + 2.0);
            let y = ROWS_TOP + (*row).min(3) as f32 * (height + 2.0);
            let state = if run.data.end_ms.is_none() {
                run.state_at(bar.now)
            } else {
                run.state()
            };
            let color = match state {
                _ if bar.open == Some(*index) => theme::accent(),
                State::Done => faded(theme::text(), 0.45),
                state => ink_of(state),
            };
            pen.fill_round(Rect::new(from, y, to - from, height), 2.0, color);
            for wait in run.data.agents.iter().flat_map(|agent| &agent.waits) {
                use ikore_core::persistence_service::WaitFor;
                let color = match wait.wait {
                    WaitFor::Quota => theme::warning(),
                    WaitFor::Call => theme::purple(),
                    WaitFor::Review | WaitFor::Answer => theme::needs(),
                };
                let (from, to) = (x(wait.start_ms), x(wait.end_ms.unwrap_or(bar.now)));
                pen.hatch(Rect::new(from, y, to - from, height), color);
            }
        }
        for moment in bar.story.iter().filter(|moment| moment.kind.marked()) {
            mark(pen, [x(moment.at), 7.0], moment.kind);
        }
    });
    pen.layer(area, |pen| {
        if bar.pulse.end.is_none() {
            let end = [x(bar.now), ROWS_TOP + 3.0];
            alive(pen, end, 2.4, theme::running(), bar.beat);
        }
        let at = x(bar.at).clamp(SIDE, width - SIDE);
        // What had not happened yet is behind a veil.
        pen.fill(
            Rect::new(
                at,
                ROWS_TOP - 2.0,
                width - SIDE - at,
                BAR_HEIGHT - ROWS_TOP - 2.0,
            ),
            faded(theme::surface(), 0.55),
        );
        if let Some(pointer) = bar.pointer {
            pen.fill(
                Rect::new(pointer - 0.5, 2.0, 1.0, BAR_HEIGHT - 4.0),
                faded(theme::text(), 0.5),
            );
        }
        pen.fill(
            Rect::new(at - 1.0, 2.0, 2.0, BAR_HEIGHT - 4.0),
            theme::accent(),
        );
        pen.disc([at, 4.0], 4.0, theme::accent());
    });
}

/// The mark of a moment above the bar.
pub(crate) fn mark(pen: &mut Pen<'_>, at: Point2, kind: MomentKind) {
    match kind {
        MomentKind::Checkpoint => pen.diamond(at, 4.0, theme::needs()),
        MomentKind::Failed => pen.cross(at, 3.0, 1.7, theme::danger()),
        MomentKind::You => pen.disc(at, 3.2, theme::accent()),
        MomentKind::Committed => pen.ring(at, 3.4, 1.4, theme::text()),
        MomentKind::Question => pen.ring(at, 3.4, 1.4, theme::needs()),
        MomentKind::QuotaOut => pen.ring(at, 3.4, 1.4, theme::warning()),
        _ => {}
    }
}

// ------------------------------------------------------------------ the comets

/// Something that went from one place to another, seen for a moment as it passes (`N202`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Comet {
    pub(crate) course: Course,
    pub(crate) since: Instant,
    pub(crate) length: Duration,
}

/// What a comet follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Course {
    /// From an agent to those after it, in the same run.
    Handoff { run: usize, agent: String },
    /// From a pipeline to the one it started.
    Link { from: usize, to: usize },
}

impl Comet {
    /// The comets of what happened between two moments of the replay.
    pub(crate) fn passing(
        story: &[Moment],
        pulses: &Pulses,
        (from, to): (Ms, Ms),
        since: Instant,
    ) -> Vec<Self> {
        if motion::reduced_motion() {
            return Vec::new();
        }
        story
            .iter()
            .filter(|moment| moment.at > from && moment.at <= to)
            .filter_map(|moment| {
                let (course, length) = match (moment.kind, &moment.agent, moment.other) {
                    (MomentKind::LinkFired, _, Some(other)) => (
                        Course::Link {
                            from: pulses.runs[moment.run].lane,
                            to: pulses.runs[other].lane,
                        },
                        620,
                    ),
                    (MomentKind::Delivered | MomentKind::Committed, Some(agent), _) => (
                        Course::Handoff {
                            run: moment.run,
                            agent: agent.clone(),
                        },
                        540,
                    ),
                    _ => return None,
                };
                Some(Self {
                    course,
                    since,
                    length: Duration::from_millis(length),
                })
            })
            .collect()
    }

    pub(crate) fn part(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.since).as_secs_f32() / self.length.as_secs_f32()
    }
}

/// A head and its tail along a curve.
pub(crate) fn paint_comet(pen: &mut Pen<'_>, curve: &[Point2; 4], part: f32) {
    let eased = motion::ease_in_out_cubic(part.clamp(0.0, 1.0));
    let leaving = 1.0 - super::pen::ramp(0.85, 1.0, part);
    for piece in (0..6u8).rev() {
        let along = (eased - f32::from(piece) * 0.035).clamp(0.0, 1.0);
        let at = crate::pipelines_v4::world::curve_point(curve, along);
        let share = (1.0 - f32::from(piece) / 6.0) * 0.85 * leaving;
        pen.disc(
            at,
            3.6 - f32::from(piece) * 0.4,
            faded(theme::accent(), share),
        );
    }
}
