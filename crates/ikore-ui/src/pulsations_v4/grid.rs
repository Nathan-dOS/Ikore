//! The grid (`R28`): the last runs of one pipeline side by side, its agents in rows, so what
//! repeats is seen. The pattern on top is counted by the app; no model is asked.

use super::history::{Cell, Grid, Ms, Pulses, State, duration};
use super::lanes::{Layout as Lanes, ink_of, short_branch};
use super::pen::{Align, Ink, Pen, mix, ramp};
use crate::appearance::profiles;
use crate::motion;
use crate::pipelines_v4::blocks::role_color;
use crate::pipelines_v4::thumb::faded;
use crate::pipelines_v4::world::{Point2, Rect};
use crate::quota_ring::contrast;
use crate::theme;

pub(crate) const NAMES: f32 = 196.0;
/// Room on the right for what each agent usually takes.
const SUMS: f32 = 150.0;
const TOP: f32 = 58.0;
const BARS: f32 = 46.0;
/// A column narrower than this cannot be read.
const NARROWEST: f32 = 34.0;

/// How many runs fit side by side.
pub(crate) fn columns(width: f32) -> usize {
    ((width - NAMES - SUMS) / NARROWEST).max(4.0) as usize
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Layout {
    column: f32,
    bars: f32,
    rows: f32,
    row: f32,
    cell: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GridHit {
    Run(usize),
    Cell { run: usize, agent: String },
}

impl Layout {
    pub(crate) fn new(grid: &Grid, size: Point2) -> Self {
        let count = grid.runs.len().max(1) as f32;
        let column = ((size[0] - NAMES - SUMS) / count).clamp(NARROWEST - 4.0, 64.0);
        let bars = TOP + 40.0;
        let rows = bars + BARS + 18.0;
        let row = ((size[1] - rows - 24.0) / grid.rows.len().max(1) as f32).clamp(20.0, 34.0);
        Self {
            column,
            bars,
            rows,
            row,
            cell: (column - 10.0).min(row - 8.0).max(9.0),
        }
    }

    fn x(&self, column: usize) -> f32 {
        NAMES + 8.0 + (column as f32 + 0.5) * self.column
    }

    pub(crate) fn hit(&self, grid: &Grid, [x, y]: Point2) -> Option<GridHit> {
        let column = (x - NAMES - 8.0) / self.column;
        if column < 0.0 {
            return None;
        }
        let run = *grid.runs.get(column as usize)?;
        let row = (y - self.rows) / self.row;
        if row >= 0.0 {
            let row = grid.rows.get(row as usize)?;
            return Some(GridHit::Cell {
                run,
                agent: row.agent.clone(),
            });
        }
        (y >= TOP - 6.0).then_some(GridHit::Run(run))
    }
}

pub(crate) struct GridLook<'a> {
    pub(crate) pulses: &'a Pulses,
    pub(crate) grid: &'a Grid,
    pub(crate) now: Ms,
    pub(crate) hover: Option<&'a GridHit>,
    /// Only the runs of this branch are lit.
    pub(crate) branch: Option<&'a str>,
    /// The branch of the project.
    pub(crate) own_branch: Option<&'a str>,
    pub(crate) beat: f32,
    /// Where the columns come from: their pulses on the lanes.
    pub(crate) lanes: &'a Lanes,
    /// How far they are, from the lanes (0) to the grid (1).
    pub(crate) part: f32,
    pub(crate) size: Point2,
}

pub(crate) fn paint(pen: &mut Pen<'_>, look: &GridLook<'_>) {
    if pen.alpha <= 0.004 {
        return;
    }
    let layout = Layout::new(look.grid, look.size);
    let part = motion::ease_in_out_cubic(look.part.clamp(0.0, 1.0));
    let words = ramp(0.35, 1.0, look.part);
    let area = Rect::new(0.0, 0.0, look.size[0], look.size[1]);
    let divider = profiles::active().profile.shape.divider;
    pen.layer(area, |pen| {
        pen.fill(Rect::new(0.0, 0.0, NAMES, area.h), theme::surface());
        pen.fill(
            Rect::new(NAMES - divider, 0.0, divider, area.h),
            theme::border(),
        );
    });
    pen.layer(area, |pen| {
        for (column, run) in look.grid.runs.iter().enumerate() {
            paint_run(pen, &layout, look, column, *run, part, words);
        }
        pen.through(words, |pen| names(pen, &layout, look));
    });
}

fn paint_run(
    pen: &mut Pen<'_>,
    layout: &Layout,
    look: &GridLook<'_>,
    column: usize,
    index: usize,
    part: f32,
    words: f32,
) {
    let run = &look.pulses.runs[index];
    let row = look.lanes.row(run.lane);
    let middle = (run.data.start_ms + run.end_or(look.now)) / 2;
    let from = look
        .lanes
        .x(middle)
        .clamp(super::lanes::NAMES, look.size[0] - 10.0);
    let x = mix(from, layout.x(column), part);
    let branch = run.data.branch.as_deref();
    let quiet = look.branch.is_some_and(|only| branch != Some(only));
    let hovered = match look.hover {
        Some(GridHit::Run(hovered) | GridHit::Cell { run: hovered, .. }) => *hovered == index,
        None => false,
    };
    pen.through(if quiet { 0.26 } else { 1.0 }, |pen| {
        let half = layout.column * 0.5;
        if hovered {
            let bottom = layout.rows + look.grid.rows.len() as f32 * layout.row;
            pen.fill_round(
                Rect::new(
                    x - half + 2.0,
                    TOP - 8.0,
                    layout.column - 4.0,
                    bottom - TOP + 14.0,
                ),
                8.0,
                theme::hover_bg(),
            );
        }
        let ink = Ink::new(
            11.0,
            if hovered {
                theme::text()
            } else {
                theme::text_muted()
            },
        );
        pen.write(
            &format!("#{}", run.data.number),
            [x, TOP + 10.0],
            ink.mono(),
            Align::Centre,
            None,
        );
        if let Some(branch) = branch {
            let own = look.own_branch == Some(branch);
            let ink = Ink::new(
                10.0,
                if own {
                    theme::text_subtle()
                } else {
                    theme::text()
                },
            );
            pen.write(
                short_branch(branch),
                [x, TOP + 25.0],
                ink,
                Align::Centre,
                Some(layout.column - 4.0),
            );
        }
        let longest = look
            .grid
            .runs
            .iter()
            .map(|run| {
                let run = &look.pulses.runs[*run];
                run.end_or(look.now) - run.data.start_ms
            })
            .max()
            .unwrap_or(1)
            .max(1);
        let took = run.end_or(look.now) - run.data.start_ms;
        // The pulse becomes the bar of its column.
        let pulse = look.lanes.unit * run.height().max(1) as f32;
        let height = mix(pulse, (took as f32 / longest as f32 * BARS).max(3.0), part);
        let base = mix(
            row.map_or(layout.bars + BARS, |row| row.base),
            layout.bars + BARS,
            part,
        );
        let state = if run.data.end_ms.is_none() {
            run.state_at(look.now)
        } else {
            run.state()
        };
        let color = if state == State::Done {
            faded(theme::text(), 0.5)
        } else {
            ink_of(state)
        };
        let wide = (layout.column - 12.0).clamp(6.0, 18.0);
        pen.fill_round(
            Rect::new(x - wide * 0.5, base - height, wide, height),
            3.0,
            color,
        );
        pen.through(words, |pen| {
            for (row, entry) in look.grid.rows.iter().enumerate() {
                let y = layout.rows + (row as f32 + 0.5) * layout.row;
                let hovered = matches!(
                    look.hover,
                    Some(GridHit::Cell { run, agent }) if *run == index && *agent == entry.agent
                );
                cell(pen, layout, look, [x, y], entry.cells[column], hovered);
            }
        });
    });
}

/// The strongest look: its marks are filled with the ink of the words, which seven to one of
/// contrast can be written on.
fn strongest() -> bool {
    profiles::active().profile.shape.divider > 1.0
}

/// The fill of a cell.
pub(crate) fn cell_fill(state: State) -> gpui::Rgba {
    let done = if strongest() { 0.3 } else { 0.36 };
    match state {
        State::Done => faded(theme::text(), done),
        State::Cancelled => faded(theme::gray(), done + 0.04),
        state if strongest() => theme::words(ink_of(state)),
        state => ink_of(state),
    }
}

/// The ink of the rounds written on a cell: the first that is readable there. The marks of the
/// light looks stand halfway, where neither the surface nor the text is.
pub(crate) fn number_on(state: State) -> gpui::Rgba {
    let surface = theme::surface();
    if profiles::active().is_v4() {
        return surface;
    }
    let fill = cell_fill(state);
    let solid = gpui::Rgba { a: 1.0, ..fill };
    let ground = theme::mix(solid, theme::bg(), fill.a);
    let least = if strongest() { 7.0 } else { 4.5 };
    [
        surface,
        theme::text(),
        gpui::white().into(),
        gpui::black().into(),
    ]
    .into_iter()
    .find(|ink| contrast(*ink, ground) >= least)
    .unwrap_or(surface)
}

fn cell(
    pen: &mut Pen<'_>,
    layout: &Layout,
    look: &GridLook<'_>,
    [x, y]: Point2,
    cell: Cell,
    hovered: bool,
) {
    let side = layout.cell;
    let rect = Rect::new(x - side * 0.5, y - side * 0.5, side, side);
    let active = profiles::active();
    let radius = if active.is_v4() {
        3.5
    } else {
        (active.profile.shape.control_radius * 0.5).clamp(1.5, 5.0)
    };
    match cell {
        Cell::Absent => {
            pen.disc([x, y], 1.6, faded(theme::text_subtle(), 0.7));
            return;
        }
        Cell::NotReached => pen.frame(
            rect,
            radius,
            faded(theme::surface(), 0.0),
            1.0,
            faded(theme::text_muted(), 0.5),
            true,
        ),
        Cell::Ran { state, turns } => {
            pen.fill_round(rect, radius, cell_fill(state));
            if state.live() {
                pen.outline(
                    rect.inflated(2.5),
                    6.0,
                    2.0,
                    faded(ink_of(state), 0.35 + 0.35 * look.beat),
                );
            }
            if turns > 1 && side >= 12.0 {
                pen.write(
                    &turns.to_string(),
                    [x, y + 3.5],
                    Ink::new(9.5, number_on(state)).strong(),
                    Align::Centre,
                    None,
                );
            }
        }
    }
    if hovered {
        pen.outline(rect.inflated(3.0), 6.0, 1.6, theme::accent());
    }
}

fn names(pen: &mut Pen<'_>, layout: &Layout, look: &GridLook<'_>) {
    let count = look.grid.runs.len();
    let lane = &look.pulses.lanes[look.grid.lane];
    pen.write(
        &lane.name,
        [16.0, TOP + 10.0],
        Ink::new(13.0, theme::text()).strong(),
        Align::Left,
        Some(NAMES - 28.0),
    );
    let runs = if count == 1 {
        "1 run".to_owned()
    } else {
        format!("the last {count} runs")
    };
    pen.write(
        &runs,
        [16.0, TOP + 26.0],
        Ink::new(11.0, theme::text_muted()),
        Align::Left,
        None,
    );
    pen.write(
        "how long",
        [16.0, layout.bars + BARS - 3.0],
        Ink::new(11.0, theme::text_subtle()),
        Align::Left,
        None,
    );
    let right = layout.x(count) - layout.column * 0.5 + 16.0;
    let strong = Ink::new(12.5, theme::text()).strong();
    let widest = look
        .grid
        .rows
        .iter()
        .map(|row| pen.measure(&row.name, strong));
    let widest = widest.fold(0.0, f32::max);
    let roles = 32.0 + widest.min(NAMES * 0.5) + 10.0;
    for (index, row) in look.grid.rows.iter().enumerate() {
        let y = layout.rows + (index as f32 + 0.5) * layout.row;
        pen.fill_round(
            Rect::new(16.0, y - 4.5, 9.0, 9.0),
            2.5,
            role_color(&row.agent),
        );
        let role_shows = NAMES - 10.0 - roles > 36.0;
        let room = if role_shows {
            roles - 40.0
        } else {
            NAMES - 46.0
        };
        pen.write(&row.name, [32.0, y + 4.0], strong, Align::Left, Some(room));
        let role = crate::pipelines_v4::blocks::readable_id(&row.agent);
        if role != row.name && role_shows {
            pen.write(
                &role,
                [roles, y + 4.0],
                Ink::new(11.0, theme::text_muted()),
                Align::Left,
                Some(NAMES - 10.0 - roles),
            );
        }
        if let Some(branch) = row.only_on.as_ref().filter(|_| row.failed == 0) {
            pen.write(
                &format!("only on {}", short_branch(branch)),
                [right, y + 4.0],
                Ink::new(11.0, theme::text_muted()),
                Align::Left,
                Some((look.size[0] - right - 12.0).max(40.0)),
            );
        } else if row.failed > 0 {
            pen.write(
                &format!("failed {} of {}", row.failed, row.ran),
                [right, y + 4.0],
                Ink::new(11.5, theme::danger()).strong(),
                Align::Left,
                None,
            );
        } else if let Some(average) = row.average {
            pen.write(
                &format!("usually {}", duration(average)),
                [right, y + 4.0],
                Ink::new(11.0, theme::text_subtle()),
                Align::Left,
                None,
            );
        }
    }
}
