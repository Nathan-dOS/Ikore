//! The trace (`R29`): the same pulse as a waterfall, a row for each run and each agent, with
//! what each took. A long pulse scrolls, and only the rows on screen are drawn.

use std::collections::HashSet;

use ikore_core::persistence_service::{TurnEnd, WaitFor};

use super::history::{
    HOUR, MINUTE, Ms, Pulse, Pulses, SECOND, State, TraceRow, agent_at, duration, worked,
};
use super::lanes::ink_of;
use super::pen::{Align, Ink, Pen};
use super::timeline::clock;
use crate::appearance::profiles;
use crate::pipelines_v4::blocks::role_color;
use crate::pipelines_v4::thumb::faded;
use crate::pipelines_v4::world::{Point2, Rect};
use crate::theme;

const NAMES: f32 = 236.0;
const NUMBERS: f32 = 104.0;
const TOP: f32 = 88.0;
const FOOT: f32 = 88.0;
const RUN_ROW: f32 = 26.0;
const AGENT_ROW: f32 = 19.0;
/// The rows get this much shorter before the trace scrolls.
const TIGHTEST: f32 = 0.78;
const INDENT: f32 = 14.0;

pub(crate) struct Layout {
    pub(crate) rows: Vec<(TraceRow, f32, f32)>,
    left: f32,
    right: f32,
    start: Ms,
    length: f64,
    /// How far the rows can be scrolled.
    pub(crate) reach: f32,
    size: Point2,
}

impl Layout {
    pub(crate) fn new(
        pulses: &Pulses,
        pulse: &Pulse,
        folded: &HashSet<String>,
        size: Point2,
        scroll: f32,
        now: Ms,
    ) -> Self {
        let rows = pulses.trace_rows(pulse, folded);
        let full = |row: &TraceRow| {
            if row.agent.is_none() {
                RUN_ROW
            } else {
                AGENT_ROW
            }
        };
        let total: f32 = rows.iter().map(full).sum();
        let room = (size[1] - TOP - FOOT).max(60.0);
        let scale = (room / total).clamp(TIGHTEST, 1.0);
        let reach = (total * scale - room).max(0.0);
        let mut y = TOP - scroll.clamp(0.0, reach);
        let rows = rows
            .into_iter()
            .map(|row| {
                let height = full(&row) * scale;
                let top = y;
                y += height;
                (row, top, height)
            })
            .collect();
        let end = pulse.end.unwrap_or(now);
        Self {
            rows,
            left: NAMES,
            right: (size[0] - NUMBERS).max(NAMES + 80.0),
            start: pulse.start,
            length: (end - pulse.start).max(MINUTE) as f64 * 1.03,
            reach,
            size,
        }
    }

    fn x(&self, at: Ms) -> f32 {
        let part = (at - self.start) as f64 / self.length;
        self.left + part as f32 * (self.right - self.left)
    }

    pub(crate) fn hit(&self, [_, y]: Point2) -> Option<&TraceRow> {
        if y < TOP || y > self.size[1] - FOOT + 8.0 {
            return None;
        }
        self.rows
            .iter()
            .find(|(_, top, height)| y >= *top && y < top + height)
            .map(|(row, _, _)| row)
    }

    /// Whether the pointer is on the arrow that folds a run.
    pub(crate) fn on_fold(&self, row: &TraceRow, x: f32) -> bool {
        let left = 28.0 + row.depth as f32 * INDENT;
        row.agent.is_none() && (left..left + 14.0).contains(&x)
    }

    /// The box of a run, for the flight inside it.
    pub(crate) fn run_box(&self, run: usize) -> Option<Rect> {
        self.rows
            .iter()
            .find(|(row, _, _)| row.run == run && row.agent.is_none())
            .map(|(_, top, height)| Rect::new(self.left, *top, self.right - self.left, *height))
    }
}

pub(crate) struct TraceLook<'a> {
    pub(crate) pulses: &'a Pulses,
    pub(crate) pulse: &'a Pulse,
    pub(crate) at: Ms,
    pub(crate) now: Ms,
    pub(crate) hover: Option<&'a TraceRow>,
    pub(crate) folded: &'a HashSet<String>,
}

pub(crate) fn paint(pen: &mut Pen<'_>, layout: &Layout, look: &TraceLook<'_>) {
    if pen.alpha <= 0.004 {
        return;
    }
    let [width, height] = layout.size;
    let body = Rect::new(0.0, TOP - 4.0, width, height - TOP - FOOT + 12.0);
    pen.layer(Rect::new(0.0, 44.0, width, height - 44.0), |pen| {
        let divider = profiles::active().profile.shape.divider;
        pen.fill(
            Rect::new(0.0, 44.0, layout.left - 8.0, height - 44.0),
            theme::surface(),
        );
        pen.fill(
            Rect::new(layout.left - 8.0, 44.0, divider, height - 44.0),
            theme::border(),
        );
        scale(pen, layout, body);
    });
    pen.layer(body, |pen| {
        for (row, top, tall) in &layout.rows {
            if top + tall >= body.y && *top <= body.bottom() {
                paint_row(pen, layout, look, row, *top, *tall);
            }
        }
        joints(pen, layout, look);
    });
    let cursor = layout.x(look.at);
    if cursor >= layout.left - 1.0 && cursor <= layout.right + 1.0 {
        let last = layout.rows.last().map_or(TOP, |(_, top, tall)| top + tall);
        pen.layer(Rect::new(0.0, 44.0, width, height - 44.0), |pen| {
            pen.fill(
                Rect::new(
                    cursor - 1.0,
                    TOP - 8.0,
                    2.0,
                    last.min(body.bottom()) - TOP + 10.0,
                ),
                faded(theme::accent(), 0.85),
            );
        });
    }
}

/// The time since the pulse began, along the top.
fn scale(pen: &mut Pen<'_>, layout: &Layout, body: Rect) {
    const STEPS: [Ms; 11] = [
        10 * SECOND,
        30 * SECOND,
        MINUTE,
        2 * MINUTE,
        5 * MINUTE,
        10 * MINUTE,
        15 * MINUTE,
        30 * MINUTE,
        HOUR,
        2 * HOUR,
        4 * HOUR,
    ];
    let pixel = layout.length / f64::from(layout.right - layout.left);
    let step = STEPS
        .into_iter()
        .find(|step| *step as f64 / pixel >= 72.0)
        .unwrap_or(12 * HOUR);
    let since = |passed: Ms| format!("+{}", duration(passed));
    // "+1 h 10 min" is longer than the ones before it: when it would touch the next, one line in
    // two keeps its name, or one in as many as it takes.
    let last = (layout.length / step as f64).floor() as Ms * step;
    let widest = (1..=last / step)
        .map(|index| pen.measure(&since(index * step), Ink::new(10.5, theme::text()).mono()))
        .fold(0.0, f32::max);
    let named = if profiles::active().is_v4() {
        1
    } else {
        ((f64::from(widest) + 10.0) / (step as f64 / pixel))
            .ceil()
            .max(1.0) as Ms
    };
    let mut passed = 0;
    while (passed as f64) < layout.length {
        let x = layout.x(layout.start + passed);
        pen.fill(
            Rect::new(x.round(), TOP - 8.0, 1.0, body.h + 4.0),
            faded(theme::border(), 0.9),
        );
        let (text, ink) = if passed == 0 {
            (clock(layout.start), Ink::new(11.0, theme::text()).strong())
        } else {
            (since(passed), Ink::new(10.5, theme::text_muted()).mono())
        };
        if (passed / step) % named == 0 {
            pen.write(&text, [x + 4.0, TOP - 13.0], ink, Align::Left, None);
        }
        passed += step;
    }
}

fn paint_row(
    pen: &mut Pen<'_>,
    layout: &Layout,
    look: &TraceLook<'_>,
    row: &TraceRow,
    top: f32,
    tall: f32,
) {
    let run = &look.pulses.runs[row.run];
    let width = layout.size[0];
    let inside = row.depth as f32 * INDENT;
    let middle = top + tall * 0.5;
    if look.hover == Some(row) {
        pen.fill(Rect::new(0.0, top, width, tall), theme::hover_bg());
    }
    let Some(index) = row.agent else {
        pen.fill(Rect::new(0.0, top, width, 1.0), faded(theme::border(), 0.7));
        let state = run.state_at(look.at);
        let (disc_fill, disc_ink) = super::map::order_disc_colors(state != State::Idle);
        pen.disc([18.0 + inside, middle], 7.0, disc_fill);
        pen.write(
            &run.order.to_string(),
            [18.0 + inside, middle + 3.4],
            Ink::new(9.5, disc_ink).strong(),
            Align::Centre,
            None,
        );
        let folded = look.folded.contains(&run.data.id);
        let arrow = [33.0 + inside, middle];
        let points: [Point2; 3] = if folded {
            [[-1.5, -3.0], [1.8, 0.0], [-1.5, 3.0]]
        } else {
            [[-3.0, -1.5], [0.0, 1.8], [3.0, -1.5]]
        };
        pen.stroke(
            &points.map(|[x, y]| [arrow[0] + x, arrow[1] + y]),
            1.3,
            theme::text_muted(),
        );
        pen.write(
            &run.label(),
            [42.0 + inside, middle + 4.2],
            Ink::new(12.0, theme::text()).strong(),
            Align::Left,
            Some(layout.left - 60.0 - inside),
        );
        let (from, to) = (layout.x(run.data.start_ms), layout.x(run.end_or(look.now)));
        let color = match run.state() {
            State::Failed => faded(theme::danger(), 0.8),
            _ => faded(theme::text(), 0.35),
        };
        pen.fill_round(
            Rect::new(from, middle - 3.0, (to - from).max(2.0), 6.0),
            3.0,
            color,
        );
        let took = run.end_or(look.now) - run.data.start_ms;
        let whole = (look.pulse.end.unwrap_or(look.now) - look.pulse.start).max(1);
        pen.write(
            &duration(took),
            [layout.right + 10.0, middle + 4.0],
            Ink::new(11.0, theme::text()).mono(),
            Align::Left,
            None,
        );
        pen.write(
            &format!("{}%", (took * 100 + whole / 2) / whole),
            [width - 14.0, middle + 4.0],
            Ink::new(11.0, theme::text_subtle()).mono(),
            Align::Right,
            None,
        );
        return;
    };
    let agent = &run.data.agents[index];
    let state = agent_at(agent, look.at);
    let mark = Rect::new(29.0 + inside, middle - 3.5, 7.0, 7.0);
    pen.fill_round(mark, 2.0, role_color(&agent.agent_id));
    pen.write(
        &agent.name,
        [42.0 + inside, middle + 4.0],
        Ink::new(
            11.5,
            if state == State::Idle {
                theme::text_subtle()
            } else {
                theme::text()
            },
        ),
        Align::Left,
        Some(layout.left - 54.0 - inside),
    );
    let thick = (tall - 8.0).max(5.0);
    let bar = |from: f32, to: f32, least: f32| {
        Rect::new(from, middle - thick * 0.5, (to - from).max(least), thick)
    };
    for turn in &agent.turns {
        let color = match turn.end {
            TurnEnd::Failed => faded(theme::danger(), 0.85),
            TurnEnd::Cancelled => faded(theme::gray(), 0.5),
            TurnEnd::Running => faded(theme::running(), 0.75),
            TurnEnd::Done => faded(theme::text(), 0.5),
        };
        let (from, to) = (
            layout.x(turn.start_ms),
            layout.x(turn.end_ms.unwrap_or(look.now)),
        );
        pen.fill_round(bar(from, to, 1.5), 2.5, color);
    }
    for wait in &agent.waits {
        let color = match wait.wait {
            WaitFor::Quota => ink_of(State::WaitingQuota),
            WaitFor::Call => ink_of(State::Asking),
            WaitFor::Review | WaitFor::Answer => ink_of(State::NeedsYou),
        };
        let (from, to) = (
            layout.x(wait.start_ms),
            layout.x(wait.end_ms.unwrap_or(look.now)),
        );
        pen.wait(bar(from, to, 1.5), faded(color, 0.9));
    }
    pen.write(
        &duration(worked(agent, look.now)),
        [layout.right + 10.0, middle + 3.8],
        Ink::new(10.5, theme::text_muted()).mono(),
        Align::Left,
        None,
    );
}

/// Where each run came from: a dashed line down from the one that started it.
fn joints(pen: &mut Pen<'_>, layout: &Layout, look: &TraceLook<'_>) {
    let head = |run: usize| {
        layout
            .rows
            .iter()
            .find(|(row, _, _)| row.run == run && row.agent.is_none())
            .map(|(_, top, tall)| top + tall * 0.5)
    };
    for run in &look.pulse.runs {
        let run_data = &look.pulses.runs[*run];
        let (Some(parent), Some(origin)) = (run_data.parent, &run_data.data.origin) else {
            continue;
        };
        let (Some(above), Some(below)) = (head(parent), head(*run)) else {
            continue;
        };
        let (from, to) = (layout.x(origin.fired_ms), layout.x(run_data.data.start_ms));
        let question = origin.kind == ikore_core::persistence_service::RunLinkKind::Consultation;
        let color = if question {
            faded(theme::purple(), 0.8)
        } else {
            faded(theme::text_muted(), 0.7)
        };
        let mut y = above + 4.0;
        while y < below {
            pen.upright(from, y, (y + 2.0).min(below), 1.0, color);
            y += 4.0;
        }
        pen.dashes(from.min(to), from.max(to), below, 1.0, color, 2.0, 2.0);
    }
}
