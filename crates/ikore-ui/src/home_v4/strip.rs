//! The pulse of a project in the last hours (`R74`): the pulses of `Pulsations` on one line. What
//! waits for the developer keeps its colour at the height of its own run, two that wait at once
//! never cover each other, and only what runs now is alive.
//!
//! Everything is a shape and nothing is a path, so twelve projects cost what one does.

use ikore_core::persistence_service::WaitFor;

use super::story::Project;
use crate::pipelines_v4::thumb::faded;
use crate::pipelines_v4::world::{Point2, Rect};
use crate::pulsations_v4::history::{HOUR, Ms, Run, State};
use crate::pulsations_v4::pen::Pen;
use crate::pulsations_v4::timeline::{clock, day_start};
use crate::theme;

/// How much time a strip shows.
pub(crate) const REACH: Ms = 8 * HOUR;
pub(crate) const HEIGHT: f32 = 46.0;
/// The ground of the pulses, from the bottom.
const FOOT: f32 = 4.0;
/// How much a pulse goes up with each agent.
const UNIT: f32 = 6.2;
/// Room after the present for the halo of what runs.
const EDGE: f32 = 9.0;
/// Two waits closer than this would be one line.
const APART: f32 = 5.0;
/// The narrowest a pulse is drawn, and the farthest a pointer still finds it.
const LEAST: f32 = 3.0;
const NEAR: f32 = 4.0;

/// A run on the strip.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shape {
    /// Its place among the runs of the project.
    pub(crate) run: usize,
    pub(crate) state: State,
    /// From, to and how high, in pixels from the ground.
    pub(crate) steps: Vec<(f32, f32, f32)>,
    /// What still waits for the developer or for quota: since where.
    pub(crate) waits: Option<(f32, WaitFor)>,
    /// The waits that are over.
    passed: Vec<(f32, f32, f32)>,
    /// Where the agent of now began.
    works: Option<f32>,
}

impl Shape {
    pub(crate) fn from(&self) -> f32 {
        self.steps.first().map_or(0.0, |step| step.0)
    }

    pub(crate) fn to(&self) -> f32 {
        self.steps.last().map_or(0.0, |step| step.1)
    }

    /// How high it is where it ends.
    pub(crate) fn top(&self) -> f32 {
        self.steps.last().map_or(0.0, |step| step.2)
    }
}

fn x_of(at: Ms, now: Ms, width: f32) -> f32 {
    let part = (at - (now - REACH)) as f32 / REACH as f32;
    (part * (width - EDGE)).max(0.0)
}

/// When what works now began: an agent that goes on after an answer works from the answer on.
fn turn_of_now(run: &Run) -> Option<Ms> {
    run.data
        .agents
        .iter()
        .flat_map(|agent| &agent.turns)
        .filter(|turn| turn.end_ms.is_none())
        .map(|turn| turn.start_ms)
        .min()
}

/// Every run of the last hours on a strip `width` wide, what is alive over the rest.
pub(crate) fn shapes(project: &Project, now: Ms, width: f32) -> Vec<Shape> {
    let x = |at: Ms| x_of(at, now, width);
    let shown: Vec<(usize, &Run)> = project
        .pulses
        .runs
        .iter()
        .enumerate()
        .filter(|(_, run)| project.runs().any(|known| std::ptr::eq(known, *run)))
        .filter(|(_, run)| run.end_or(now) > now - REACH && run.data.start_ms <= now)
        .collect();
    let most = shown.iter().map(|(_, run)| run.height()).max();
    let unit = UNIT.min((HEIGHT - FOOT - 8.0) / most.unwrap_or(1).max(1) as f32);
    let mut found: Vec<Shape> = shown
        .into_iter()
        .map(|(index, run)| {
            let (from, end) = (x(run.data.start_ms), x(run.end_or(now)));
            let to = end.max(from + LEAST).min(width - EDGE);
            let from = from.min(to - LEAST);
            let mut steps = Vec::new();
            let (mut at, mut height) = (from, 0.0);
            for (when, many) in run.steps() {
                let next = x(*when).clamp(from, to);
                // The first agent begins with the run: a sliver on the ground says nothing.
                if next - at > 1.0 {
                    steps.push((at, next, height));
                    at = next;
                }
                height = *many as f32 * unit;
            }
            // One that waits for its turn still has a place on the line.
            steps.push((at, to, if height > 0.0 { height } else { 2.0 }));
            let waits = run.data.agents.iter().flat_map(|agent| &agent.waits);
            let open = waits
                .clone()
                .filter(|wait| wait.end_ms.is_none() && wait.wait != WaitFor::Call)
                .min_by_key(|wait| wait.start_ms)
                .filter(|_| run.data.end_ms.is_none());
            let passed = waits
                .filter(|wait| wait.wait != WaitFor::Call)
                .filter_map(|wait| {
                    let end = wait.end_ms?;
                    let height = run.height_at(wait.start_ms) as f32 * unit;
                    let (a, b) = (x(wait.start_ms).max(from), x(end).min(to));
                    (b - a > 2.0).then_some((a, b, height))
                })
                .collect();
            let state = run.state_at(now);
            Shape {
                run: index,
                state,
                works: (state == State::Running && run.data.end_ms.is_none())
                    .then(|| turn_of_now(run).map_or(at, |since| x(since).clamp(from, to))),
                waits: open.map(|wait| (x(wait.start_ms).clamp(from, to), wait.wait)),
                passed,
                steps,
            }
        })
        .collect();
    // What waits is drawn over what is over, and what runs over everything.
    found.sort_by_key(|shape| {
        let run = &project.pulses.runs[shape.run];
        let alive = match (shape.works, shape.waits) {
            (Some(_), _) => 2,
            (None, Some(_)) => 1,
            _ => 0,
        };
        (alive, run.data.start_ms, shape.run)
    });
    lift(&mut found);
    found
}

/// Every wait reaches the present, so two at the same height would be one: the newer goes up.
fn lift(shapes: &mut [Shape]) {
    let mut taken: Vec<f32> = Vec::new();
    let ceiling = HEIGHT - FOOT - 4.0;
    for shape in shapes
        .iter_mut()
        .filter(|shape| shape.waits.is_some() || shape.works.is_some())
    {
        let top = shape.top();
        let mut height = top;
        while taken.iter().any(|other| (other - height).abs() < APART) && height < ceiling {
            height += 1.0;
        }
        let height = height.min(ceiling);
        taken.push(height);
        let up = height - top;
        for step in shape.steps.iter_mut().filter(|step| step.2 > 2.0) {
            step.2 += up;
        }
    }
}

/// The run under a point of the strip: the smallest of those there.
pub(crate) fn hit(shapes: &[Shape], [x, y]: Point2) -> Option<usize> {
    let ground = HEIGHT - FOOT;
    shapes
        .iter()
        .filter(|shape| x >= shape.from() - NEAR && x <= shape.to() + NEAR)
        .filter(|shape| {
            let height = shape
                .steps
                .iter()
                .filter(|(from, to, _)| x >= from - NEAR && x <= to + NEAR)
                .map(|step| step.2)
                .fold(0.0, f32::max);
            y >= ground - height - NEAR && y <= HEIGHT
        })
        .min_by(|a, b| {
            let line = |shape: &Shape| {
                // On the very line of one that waits or runs, it is that one.
                let on = (ground - shape.top() - y).abs() < 3.0;
                (!on, shape.to() - shape.from())
            };
            let (a, b) = (line(a), line(b));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
        })
        .map(|shape| shape.run)
}

pub(crate) struct Look {
    /// The run under the pointer, or the one the panel is about.
    pub(crate) hot: Option<usize>,
    pub(crate) beat: f32,
    /// How much of the strip already grew from the left (`R82`).
    pub(crate) grown: f32,
}

pub(crate) fn paint(pen: &mut Pen<'_>, shapes: &[Shape], width: f32, look: &Look) {
    let ground = HEIGHT - FOOT;
    let ink = theme::text();
    pen.layer(
        Rect::new(-2.0, 0.0, (width + 4.0) * look.grown, HEIGHT),
        |pen| {
            pen.fill(
                Rect::new(0.0, ground, width - EDGE, 1.0),
                faded(theme::text_muted(), 0.22),
            );
            for shape in shapes {
                one(pen, shape, ground, look.hot == Some(shape.run), ink);
            }
            for shape in shapes {
                alive(pen, shape, ground, look.beat);
            }
        },
    );
}

fn one(pen: &mut Pen<'_>, shape: &Shape, ground: f32, hot: bool, ink: gpui::Rgba) {
    let (line, edge) = if hot { (2.0, 1.0) } else { (1.3, 0.78) };
    let edge = if shape.state == State::Cancelled {
        faded(theme::gray(), edge)
    } else {
        faded(ink, edge)
    };
    let ended = shape.waits.is_none() && shape.works.is_none();
    let mut before = 0.0;
    for (from, to, height) in &shape.steps {
        pen.fill(
            Rect::new(*from, ground - height, to - from, *height),
            faded(ink, if hot { 0.14 } else { 0.065 }),
        );
        pen.level(
            from - line * 0.5,
            to + line * 0.5,
            ground - height,
            line,
            edge,
        );
        pen.upright(*from, ground - before, ground - height, line, edge);
        before = *height;
    }
    if ended {
        let (color, line) = if shape.state == State::Failed {
            (theme::danger(), 2.2)
        } else {
            (edge, line)
        };
        pen.upright(shape.to(), ground, ground - before, line, color);
    }
    for (from, to, height) in &shape.passed {
        // The colour goes with the wait; its dashes stay.
        pen.level(*from, *to, ground - height, line + 0.6, theme::surface());
        pen.dashes(
            *from,
            *to,
            ground - height,
            1.5,
            theme::text_muted(),
            4.0,
            3.0,
        );
    }
}

fn alive(pen: &mut Pen<'_>, shape: &Shape, ground: f32, beat: f32) {
    let y = ground - shape.top();
    let to = shape.to();
    if let Some((from, wait)) = shape.waits {
        let color = if wait == WaitFor::Quota {
            theme::warning()
        } else {
            theme::needs()
        };
        pen.level(from, to, y, 2.6, color);
        pen.disc([to, y], 3.4, color);
    } else if let Some(from) = shape.works {
        let color = theme::running();
        pen.level(from, to, y, 2.4, faded(color, 0.55 + 0.45 * beat));
        pen.disc([to, y], 3.6 + 4.0 * beat, faded(color, 0.34 * (1.0 - beat)));
        pen.disc([to, y], 3.6, color);
    }
}

/// The hours under the strips: every second one, without the one the present would cover.
pub(crate) fn hours(now: Ms, width: f32) -> Vec<(f32, String)> {
    let first = now - REACH;
    let mut at = day_start(first);
    let mut found = Vec::new();
    while at < now {
        let x = x_of(at, now, width);
        if at > first && width - EDGE - x > 62.0 {
            found.push((x, clock(at)));
        }
        at += 2 * HOUR;
    }
    found
}
