//! The lanes (`N204`): one for each pipeline, with every run as a pulse. The width is how long
//! it took, the height how many agents took part, and colour is only state (`R21`–`R24`). Far
//! away a pulse is a spike; close by, its agents show inside. Only what the window of time
//! shows is drawn.

use gpui::Rgba;
use ikore_core::persistence_service::{RunLinkKind, TurnEnd, WaitFor};

use super::history::{HOUR, Ms, Pulses, Run, State, agent_at, first_start};
use super::pen::{Align, Ink, Pen, cut_curve};
use super::timeline::{Span, Tick, next_day, shaded_day, ticks};
use crate::appearance::profiles;
use crate::motion;
use crate::pipelines_v4::thumb::faded;
use crate::pipelines_v4::world::{Point2, Rect};
use crate::theme;

/// The column of names and the ruler.
pub(crate) const NAMES: f32 = 168.0;
pub(crate) const RULER: f32 = 28.0;
/// Room under the last lane for the zoom buttons.
const FOOT: f32 = 50.0;
const RIGHT: f32 = 14.0;
const TALLEST: f32 = 96.0;
const SHORTEST: f32 = 28.0;
/// A pulse narrower than this is a spike.
const SPIKE: f32 = 3.5;
/// With more time than this on screen, only the pulse under the pointer shows its cascade.
const CASCADES: f64 = 2.6 * 24.0 * HOUR as f64;
/// The cascade grows in this long, each link a little after the last (`N204`).
const GROW: f32 = 0.320;
const GROW_NEXT: f32 = 0.040;

/// The colour of a state. What ended well has none (`R23`).
pub(crate) fn ink_of(state: State) -> Rgba {
    match state {
        State::NeedsYou => theme::needs(),
        State::WaitingQuota => theme::warning(),
        State::Running => theme::running(),
        State::Asking => theme::purple(),
        State::Queued => theme::text_muted(),
        State::Failed => theme::danger(),
        State::Cancelled => theme::gray(),
        State::Done => theme::text(),
        State::Idle => theme::text_subtle(),
    }
}

fn ink_of_wait(wait: WaitFor) -> Rgba {
    match wait {
        WaitFor::Review | WaitFor::Answer => theme::needs(),
        WaitFor::Quota => theme::warning(),
        WaitFor::Call => theme::purple(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Row {
    /// Index of the lane in [`Pulses::lanes`].
    pub(crate) lane: usize,
    pub(crate) top: f32,
    pub(crate) height: f32,
    /// Where its pulses stand.
    pub(crate) base: f32,
}

/// Where everything is for a size, a window of time and a set of lanes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Layout {
    pub(crate) size: Point2,
    pub(crate) span: Span,
    pub(crate) rows: Vec<Row>,
    /// The height of one agent.
    pub(crate) unit: f32,
}

impl Layout {
    pub(crate) fn new(pulses: &Pulses, shown: &[usize], size: Point2, span: Span) -> Self {
        let room = (size[1] - RULER - FOOT) / shown.len().max(1) as f32;
        let height = room.clamp(SHORTEST, TALLEST);
        let rows = shown
            .iter()
            .enumerate()
            .map(|(index, lane)| {
                let top = RULER + 6.0 + index as f32 * height;
                Row {
                    lane: *lane,
                    top,
                    height,
                    base: top + height - 6.0,
                }
            })
            .collect();
        let most = pulses
            .runs
            .iter()
            .map(Run::height)
            .max()
            .unwrap_or(4)
            .max(4);
        Self {
            size,
            span,
            rows,
            unit: (height - 16.0) / most as f32,
        }
    }

    /// How many pixels the window of time takes.
    pub(crate) fn width(size: Point2) -> f32 {
        (size[0] - NAMES - RIGHT).max(1.0)
    }

    pub(crate) fn x(&self, at: Ms) -> f32 {
        self.x_of(at as f64)
    }

    fn x_of(&self, at: f64) -> f32 {
        let part = (at - self.span.from) / self.span.length();
        NAMES + (part * f64::from(Self::width(self.size))) as f32
    }

    pub(crate) fn time(&self, x: f32) -> f64 {
        let part = f64::from((x - NAMES) / Self::width(self.size));
        self.span.from + part * self.span.length()
    }

    pub(crate) fn row(&self, lane: usize) -> Option<&Row> {
        self.rows.iter().find(|row| row.lane == lane)
    }

    /// The runs the window of time and the lanes show: nothing else is drawn or hit.
    pub(crate) fn visible(&self, pulses: &Pulses, now: Ms) -> Vec<usize> {
        let edge = self.span.length() * 0.02;
        let (from, to) = (self.span.from - edge, self.span.to + edge);
        pulses
            .runs
            .iter()
            .enumerate()
            .filter(|(_, run)| {
                run.data.start_ms as f64 <= to
                    && run.end_or(now) as f64 >= from
                    && self.row(run.lane).is_some()
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// The box of a pulse, for the flight to the map.
    pub(crate) fn pulse_box(&self, run: &Run, now: Ms) -> Option<Rect> {
        let row = self.row(run.lane)?;
        let height = self.unit * run.height().max(1) as f32;
        let from = self.x(run.data.start_ms);
        let to = self.x(run.end_or(now)).max(from + 4.0);
        Some(Rect::new(
            from,
            row.base - height - 2.0,
            to - from,
            height + 4.0,
        ))
    }

    /// The pulse under the pointer, the nearest when two are close.
    pub(crate) fn hit(
        &self,
        pulses: &Pulses,
        lit: &[bool],
        [x, y]: Point2,
        now: Ms,
    ) -> Option<usize> {
        if x < NAMES || y < RULER {
            return None;
        }
        let mut best: Option<(f32, usize)> = None;
        for index in self.visible(pulses, now) {
            let run = &pulses.runs[index];
            let Some(row) = self.row(run.lane).filter(|_| lit[run.pulse]) else {
                continue;
            };
            let height = self.unit * run.height().max(1) as f32;
            if y < row.base - height - 7.0 || y > row.base + 5.0 {
                continue;
            }
            let from = self.x(run.data.start_ms);
            let to = self.x(run.end_or(now)).max(from + 0.5);
            let reach = if to - from < 6.0 { 5.0 } else { 2.0 };
            if x < from - reach || x > to + reach {
                continue;
            }
            // Something that still runs wins over what ended beside it.
            let open = if run.data.end_ms.is_none() { 0.2 } else { 0.0 };
            let away = (x - (from + to) * 0.5).abs() / (to - from + 8.0) - open;
            if best.is_none_or(|(least, _)| away < least) {
                best = Some((away, index));
            }
        }
        best.map(|(_, index)| index)
    }
}

/// What the lanes need besides where they are.
pub(crate) struct Look<'a> {
    pub(crate) pulses: &'a Pulses,
    pub(crate) now: Ms,
    /// Which pulses the filter leaves lit.
    pub(crate) lit: &'a [bool],
    /// The pulse under the pointer, and for how many seconds.
    pub(crate) hot: Option<(usize, f32)>,
    /// The pulse just closed: it stays lit for a while.
    pub(crate) recent: Option<usize>,
    /// The soft beat of what is alive, from 0 to 1.
    pub(crate) beat: f32,
    /// How much of the opening sweep passed.
    pub(crate) sweep: f32,
    /// The branch of the project: the others are named on their pulses.
    pub(crate) branch: Option<&'a str>,
    /// The stretch being chosen on the ruler.
    pub(crate) range: Option<(f32, f32)>,
}

impl Look<'_> {
    fn strength(&self, pulse: usize) -> f32 {
        let mut strength = 1.0;
        if self.hot.is_some_and(|(hot, _)| hot != pulse) {
            strength *= 0.3;
        }
        if !self.lit[pulse] {
            strength *= 0.12;
        }
        strength
    }

    fn hot(&self, pulse: usize) -> bool {
        self.hot.is_some_and(|(hot, _)| hot == pulse) || self.recent == Some(pulse)
    }

    /// Lit because it was just closed, and not because of the pointer.
    fn fresh(&self, pulse: usize) -> bool {
        self.recent == Some(pulse) && self.hot.is_none_or(|(hot, _)| hot != pulse)
    }
}

pub(crate) fn paint(pen: &mut Pen<'_>, layout: &Layout, look: &Look<'_>) {
    if pen.alpha <= 0.004 {
        return;
    }
    let [width, height] = layout.size;
    let marks = ticks(layout.span, Layout::width(layout.size), look.now);
    let part = motion::ease_out_cubic(look.sweep.clamp(0.0, 1.0));
    let field = Rect::new(NAMES, RULER, width - NAMES, height - RULER);
    pen.layer(field, |pen| ground(pen, layout, look, &marks));
    pen.layer(Rect::new(NAMES, RULER, field.w * part, field.h), |pen| {
        let shown = layout.visible(look.pulses, look.now);
        cascades(pen, layout, look, &shown);
        let mut names = Names::default();
        let hot = |run: &&usize| look.hot(look.pulses.runs[**run].pulse);
        // What is lit goes last, over the rest.
        for lit in [false, true] {
            for run in shown.iter().filter(|run| hot(run) == lit) {
                pulse(pen, layout, look, &look.pulses.runs[*run], &mut names);
            }
        }
    });
    pen.layer(Rect::new(NAMES, 0.0, width - NAMES, height), |pen| {
        if part < 1.0 {
            // The sweep that opens the screen, like a needle that starts to draw.
            let x = NAMES + field.w * part;
            let clear = faded(theme::running(), 0.0);
            pen.fill_across(
                Rect::new(x - 60.0, RULER, 60.0, field.h),
                clear,
                faded(theme::running(), 0.16),
            );
            pen.fill(
                Rect::new(x - 1.0, RULER, 2.0, field.h),
                faded(theme::running(), 0.7),
            );
        }
        now_line(pen, layout, look.now);
        ruler(pen, layout, &marks);
        if let Some((a, b)) = look.range {
            let (from, to) = (a.min(b), a.max(b));
            pen.fill(
                Rect::new(from, RULER, to - from, field.h),
                faded(theme::accent(), 0.12),
            );
            for x in [from, to] {
                pen.fill(
                    Rect::new(x, RULER, 1.0, field.h),
                    faded(theme::accent(), 0.8),
                );
            }
        }
    });
}

fn ground(pen: &mut Pen<'_>, layout: &Layout, look: &Look<'_>, marks: &[Tick]) {
    let [width, height] = layout.size;
    let mut day = super::timeline::day_start(layout.span.from as Ms);
    while (day as f64) < layout.span.to {
        let next = next_day(day);
        if shaded_day(day) {
            let from = layout.x(day).max(NAMES);
            let to = layout.x(next).min(width);
            pen.fill(
                Rect::new(from, RULER, to - from, height - RULER),
                faded(theme::text(), 0.022),
            );
        }
        day = next;
    }
    for mark in marks {
        let x = layout.x(mark.at).round();
        pen.fill(
            Rect::new(x, RULER, 1.0, height - RULER),
            faded(theme::border(), 0.7),
        );
    }
    let _ = look;
    for row in &layout.rows {
        let end = (row.top + row.height).round();
        pen.fill(
            Rect::new(NAMES, end - 0.5, width - NAMES, 1.0),
            faded(theme::border(), 0.8),
        );
        pen.fill(
            Rect::new(NAMES, row.base.round(), width - NAMES, 1.0),
            faded(theme::text_muted(), 0.22),
        );
    }
}

/// A clipped date or clock can look like a different time. Leave the tick
/// in place, but only draw a complete label in the active profile.
pub(super) fn ruler_label_x(x: f32, width: f32, measure: impl FnOnce() -> f32) -> Option<f32> {
    let left = x + 4.0;
    (profiles::active().is_v4() || left + measure() <= width).then_some(left)
}

fn ruler(pen: &mut Pen<'_>, layout: &Layout, marks: &[Tick]) {
    let width = layout.size[0];
    let divider = profiles::active().profile.shape.divider;
    pen.fill(
        Rect::new(NAMES, 0.0, width - NAMES, RULER),
        theme::surface(),
    );
    pen.fill(
        Rect::new(NAMES, RULER - divider, width - NAMES, divider),
        theme::border(),
    );
    for mark in marks {
        let x = layout.x(mark.at);
        if x < NAMES - 2.0 || x > width - 10.0 {
            continue;
        }
        pen.fill(
            Rect::new(x.round(), RULER - 6.0, 1.0, 6.0),
            faded(theme::text_muted(), 0.5),
        );
        let ink = Ink::new(
            11.0,
            if mark.day {
                theme::text()
            } else {
                theme::text_muted()
            },
        );
        let ink = if mark.day { ink.strong() } else { ink.mono() };
        if let Some(left) = ruler_label_x(x, width, || pen.measure(&mark.label, ink)) {
            pen.write(&mark.label, [left, 18.0], ink, Align::Left, None);
        }
    }
}

fn now_line(pen: &mut Pen<'_>, layout: &Layout, now: Ms) {
    let [width, height] = layout.size;
    let x = layout.x(now);
    if x < NAMES || x > width {
        return;
    }
    let field = height - RULER;
    pen.fill_across(
        Rect::new(x - 40.0, RULER, 40.0, field),
        faded(theme::running(), 0.0),
        faded(theme::running(), 0.07),
    );
    pen.fill(
        Rect::new(x.round(), RULER, 1.0, field),
        faded(theme::running(), 0.65),
    );
    let ink = Ink::new(
        10.5,
        if profiles::active().is_v4() {
            theme::surface()
        } else {
            theme::on_accent()
        },
    )
    .strong();
    let wide = pen.measure("now", ink) + 12.0;
    pen.fill_round(
        Rect::new(x - wide * 0.5, RULER + 3.0, wide, 16.0),
        8.0,
        theme::running(),
    );
    pen.write("now", [x, RULER + 14.5], ink, Align::Centre, None);
}

// ------------------------------------------------------------------ the cascade

fn cascades(pen: &mut Pen<'_>, layout: &Layout, look: &Look<'_>, shown: &[usize]) {
    let everyone = layout.span.length() <= CASCADES;
    let pulses = look.pulses;
    for index in shown {
        let run = &pulses.runs[*index];
        let (Some(parent), Some(origin)) = (run.parent, &run.data.origin) else {
            continue;
        };
        let hot = look.hot(run.pulse);
        if !everyone && !hot {
            continue;
        }
        let parent = &pulses.runs[parent];
        let (Some(above), Some(below)) = (layout.row(parent.lane), layout.row(run.lane)) else {
            continue;
        };
        let strength = if hot {
            0.95
        } else {
            0.26 * look.strength(run.pulse)
        };
        if strength < 0.02 {
            continue;
        }
        let height = |run: &Run, at: Ms| layout.unit * (run.height_at(at) as f32).max(0.5);
        let from = [
            layout.x(origin.fired_ms),
            above.base - height(parent, origin.fired_ms),
        ];
        let question = origin.kind == RunLinkKind::Consultation;
        // A question stays in its lane: it goes over the pulse and comes back (`F28-Q74`).
        let to = if parent.lane == run.lane {
            [layout.x(run.data.start_ms), from[1] - 1.0]
        } else {
            [layout.x(run.data.start_ms), below.base - 1.0]
        };
        if from[0].max(to[0]) < NAMES || from[0].min(to[0]) > layout.size[0] {
            continue;
        }
        let part = match look.hot {
            Some((pulse, seconds)) if pulse == run.pulse && !motion::reduced_motion() => {
                let wait = GROW_NEXT * run.order as f32;
                motion::ease_out_cubic(((seconds - wait) / GROW).clamp(0.0, 1.0))
            }
            _ => 1.0,
        };
        if part <= 0.0 {
            continue;
        }
        let color = if question {
            theme::purple()
        } else if look.fresh(run.pulse) {
            theme::accent()
        } else if hot {
            theme::text()
        } else {
            theme::text_muted()
        };
        let color = faded(color, strength);
        let width = if hot { 1.4 } else { 1.0 };
        let drop = to[1] - from[1];
        let curve = if parent.lane == run.lane {
            let rise = (layout.unit * 1.6).clamp(7.0, 16.0);
            [from, [from[0], from[1] - rise], [to[0], to[1] - rise], to]
        } else {
            [
                from,
                [from[0], from[1] + drop * 0.55],
                [to[0], to[1] - drop * 0.55],
                to,
            ]
        };
        let grown = cut_curve(curve, part);
        pen.curve(grown, width, color, question.then_some([3.0, 2.5]));
        pen.disc(grown[3], if hot { 2.4 } else { 1.6 }, color);
        // An answer that went back is a dashed line up (`R30`).
        if let Some(back) = origin.returned_ms.filter(|_| hot && part >= 1.0) {
            let start = [
                layout.x(back),
                if parent.lane == run.lane {
                    from[1] - 1.0
                } else {
                    below.base - height(run, back - 1)
                },
            ];
            let end = [layout.x(back) + 2.0, above.base - height(parent, back)];
            if parent.lane != run.lane {
                let rise = end[1] - start[1];
                let curve = [
                    start,
                    [start[0], start[1] + rise * 0.55],
                    [end[0], end[1] - rise * 0.55],
                    end,
                ];
                pen.curve(curve, 1.2, faded(theme::text(), 0.55), Some([3.0, 3.0]));
            }
        }
    }
}

// ------------------------------------------------------------------ one pulse

/// The names already written in each lane, so two never overlap.
#[derive(Default)]
struct Names(Vec<(usize, f32, f32)>);

impl Names {
    fn free(&mut self, lane: usize, from: f32, to: f32) -> bool {
        let free = !self
            .0
            .iter()
            .any(|(known, a, b)| *known == lane && from < *b + 6.0 && to > *a - 6.0);
        if free {
            self.0.push((lane, from, to));
        }
        free
    }
}

fn end_ink(run: &Run, now: Ms) -> Rgba {
    ink_of(if run.data.end_ms.is_none() {
        run.state_at(now)
    } else {
        run.state()
    })
}

/// A dot with a halo that beats: it is alive.
pub(crate) fn alive(pen: &mut Pen<'_>, at: Point2, radius: f32, color: Rgba, beat: f32) {
    pen.disc(
        at,
        radius + 3.0 + 3.0 * beat,
        faded(color, 0.18 + 0.2 * beat),
    );
    pen.disc(at, radius, color);
}

fn pulse(pen: &mut Pen<'_>, layout: &Layout, look: &Look<'_>, run: &Run, names: &mut Names) {
    let Some(row) = layout.row(run.lane) else {
        return;
    };
    let strength = look.strength(run.pulse);
    let hot = look.hot(run.pulse);
    let place = Place {
        base: row.base,
        unit: layout.unit,
        from: layout.x(run.data.start_ms),
        to: layout.x(run.end_or(look.now)),
        left: NAMES,
        right: layout.size[0],
    };
    let ink = if look.fresh(run.pulse) {
        theme::accent()
    } else {
        theme::text()
    };
    pen.through(strength, |pen| {
        one(
            pen,
            run,
            &place,
            &|at| layout.x(at),
            look.now,
            hot,
            ink,
            look.beat,
        );
        let wide = place.to - place.from;
        if run.parent.is_some() || wide <= 26.0 || row.height < 38.0 {
            return;
        }
        // Only a branch that is not the project's own is worth its name here.
        let branch = run.data.branch.as_deref();
        let label = match branch.filter(|branch| look.branch.is_some_and(|own| own != *branch)) {
            Some(branch) => format!("#{} · {}", run.data.number, short_branch(branch)),
            None => format!("#{}", run.data.number),
        };
        let color = if look.fresh(run.pulse) {
            theme::accent()
        } else if hot {
            theme::text()
        } else {
            theme::text_muted()
        };
        let ink = Ink::new(10.5, color).mono();
        let room = (wide + 40.0).max(60.0);
        let long = pen.measure(&label, ink).min(room);
        // The name of a pulse that began before the window stays at its edge.
        let x = place.from.max(NAMES + 4.0);
        if x + 20.0 < place.to && names.free(run.lane, x, x + long) {
            let top = row.base - layout.unit * run.height().max(1) as f32;
            pen.write(
                &label,
                [x, (top - 5.0).max(row.top + 10.0)],
                ink,
                Align::Left,
                Some(room),
            );
        }
    });
}

/// `feat/canvas-zoom` is `canvas-zoom` where there is little room.
pub(crate) fn short_branch(branch: &str) -> &str {
    branch.rsplit('/').next().unwrap_or(branch)
}

/// Where one pulse stands.
pub(crate) struct Place {
    pub(crate) base: f32,
    pub(crate) unit: f32,
    pub(crate) from: f32,
    pub(crate) to: f32,
    /// Nothing is drawn outside of these.
    pub(crate) left: f32,
    pub(crate) right: f32,
}

/// Draws a run as a pulse, wherever it is: the lanes and the strip of the Home share it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn one(
    pen: &mut Pen<'_>,
    run: &Run,
    place: &Place,
    x: &dyn Fn(Ms) -> f32,
    now: Ms,
    hot: bool,
    ink: Rgba,
    beat: f32,
) {
    let (from, to) = (place.from, place.to.max(place.from + 0.5));
    if to < place.left - 6.0 || from > place.right + 6.0 {
        return;
    }
    let open = run.data.end_ms.is_none();
    let tall = place.unit * (run.height() as f32).max(0.6);
    let top = place.base - tall;
    let end = end_ink(run, now);
    if to - from < SPIKE {
        let x = (from + to) * 0.5;
        let color = if open || run.state() != State::Done {
            end
        } else {
            faded(ink, if hot { 1.0 } else { 0.8 })
        };
        pen.stroke(
            &[[x - 2.2, place.base], [x - 0.3, top], [x + 1.9, place.base]],
            if hot { 1.8 } else { 1.25 },
            color,
        );
        if open {
            alive(pen, [x, top], 2.6, end, beat);
        }
        return;
    }
    let line = if hot { 1.6 } else { 1.2 };
    let edge = faded(ink, if hot { 1.0 } else { 0.82 });
    // The stretches between one agent that begins and the next, with how high the pulse is.
    let mut stretches: Vec<(f32, f32, f32)> = Vec::new();
    let (mut at, mut height) = (from, 0.0);
    for (when, steps) in run.steps() {
        let step = x(*when).clamp(from, to);
        stretches.push((at, step, height));
        (at, height) = (step, *steps as f32 * place.unit);
    }
    stretches.push((at, to, height));

    let (bright, dim) = (if hot { 0.24 } else { 0.13 }, 0.015);
    for (a, b, height) in &stretches {
        if *height <= 0.0 {
            // Waited for a place: a dotted line on the ground.
            pen.dashes(
                *a,
                *b,
                place.base - 0.5,
                1.0,
                faded(theme::text_muted(), 0.9),
                1.5,
                3.0,
            );
            continue;
        }
        // One light for the whole pulse, whatever the height of the stretch.
        let share = dim + (bright - dim) * (height / tall);
        pen.fill_down(
            Rect::new(*a, place.base - height, b - a, *height),
            faded(ink, share),
            faded(ink, dim),
        );
    }
    if to - from > 46.0 && place.unit >= 3.2 {
        agents(pen, run, place, x, now, hot);
    }
    let mut waits: Vec<(f32, f32, Rgba)> = run
        .data
        .agents
        .iter()
        .flat_map(|agent| &agent.waits)
        .map(|wait| {
            let color = match (wait.end_ms, wait.wait) {
                (_, WaitFor::Call) => theme::purple(),
                (None, wait) => ink_of_wait(wait),
                // A wait that passed keeps its dashes and gives the colour back (`R23`).
                _ => theme::text_muted(),
            };
            (x(wait.start_ms), x(wait.end_ms.unwrap_or(now)), color)
        })
        .collect();
    waits.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut before = 0.0;
    let last = stretches.len() - 1;
    for (index, (a, b, height)) in stretches.iter().enumerate() {
        if *height > before {
            pen.upright(
                *a,
                place.base - before,
                place.base - height - line * 0.5,
                line,
                edge,
            );
        }
        before = *height;
        if *height <= 0.0 {
            continue;
        }
        let y = place.base - height;
        let mut drawn = *a;
        for (from, to, color) in waits.iter().filter(|wait| wait.1 > *a && wait.0 < *b) {
            let (from, to) = (from.max(drawn), to.min(*b));
            pen.level(drawn, from, y, line, edge);
            pen.dashes(from, to, y, line + 0.3, *color, 4.0, 3.0);
            drawn = drawn.max(to);
        }
        let going = open && index == last && run.state_at(now) == State::Running;
        pen.level(drawn, *b, y, line, if going { end } else { edge });
    }
    let y = place.base - before;
    let state = run.state();
    if open {
        dashed_down(pen, to, y, place.base, line, faded(end, 0.5));
        alive(pen, [to, y], 3.2, end, beat);
    } else if state == State::Cancelled {
        dashed_down(pen, to, y, place.base, line, end);
    } else {
        let failed = state == State::Failed;
        let (width, color) = if failed {
            (line + 0.5, end)
        } else {
            (line, edge)
        };
        pen.upright(to, y - line * 0.5, place.base, width, color);
        if failed && to - from > 7.0 {
            pen.cross([to + 6.0, y - 4.0], 2.8, 1.6, end);
        }
    }
}

fn dashed_down(pen: &mut Pen<'_>, x: f32, from: f32, to: f32, width: f32, color: Rgba) {
    let mut y = from;
    while y < to {
        pen.upright(x, y, (y + 3.0).min(to), width, color);
        y += 6.0;
    }
}

/// The agents inside a pulse seen from close by, the first at the bottom.
fn agents(pen: &mut Pen<'_>, run: &Run, place: &Place, x: &dyn Fn(Ms) -> f32, now: Ms, hot: bool) {
    let height = (place.unit - 1.6).max(1.0);
    for (index, agent) in run.agents().enumerate() {
        let y = place.base - place.unit * (index + 1) as f32 + 0.8;
        for turn in &agent.turns {
            let from = x(turn.start_ms).max(place.from);
            let to = x(turn.end_ms.unwrap_or(now)).min(place.to);
            let color = match turn.end {
                TurnEnd::Failed => faded(theme::danger(), 0.72),
                TurnEnd::Cancelled => faded(theme::gray(), 0.45),
                TurnEnd::Running => faded(theme::running(), 0.5),
                TurnEnd::Done => faded(theme::text(), if hot { 0.3 } else { 0.2 }),
            };
            pen.fill(Rect::new(from, y, to - from, height), color);
        }
        for wait in &agent.waits {
            let from = x(wait.start_ms).max(place.from);
            let to = x(wait.end_ms.unwrap_or(now)).min(place.to);
            let color = if wait.end_ms.is_none() || wait.wait == WaitFor::Call {
                ink_of_wait(wait.wait)
            } else {
                theme::text_muted()
            };
            if to - from > 1.0 {
                pen.hatch(Rect::new(from, y, to - from, height), faded(color, 0.7));
            }
        }
        if height < 7.5 {
            continue;
        }
        let Some(first) = first_start(agent) else {
            continue;
        };
        let from = x(first).max(place.from).max(place.left) + 3.0;
        let ends = agent.turns.last().and_then(|turn| turn.end_ms);
        let to = x(ends.unwrap_or(now)).min(place.to);
        if to - from > 30.0 {
            let quiet = agent_at(agent, now) == State::Idle;
            let ink = Ink::new(9.5, faded(theme::text(), if quiet { 0.6 } else { 0.9 }));
            pen.write(
                &agent.name,
                [from, y + height - 1.8],
                ink,
                Align::Left,
                Some(to - from - 4.0),
            );
        }
    }
}
