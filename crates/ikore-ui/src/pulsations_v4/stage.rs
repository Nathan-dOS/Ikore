//! Between one level and the next (`N188`, `N204`): the pulses become the pipelines of the map,
//! a pipeline becomes its drawing, the columns slide into the grid. Every way in has the same
//! way out, and with reduced motion they are all one short fade.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::grid::{self, GridHit, GridLook};
use super::history::{Grid, Moment, Ms, Pulses, TraceRow};
use super::inside::{self, Block, Drawing, InsideLook};
use super::lanes::{self, Look};
use super::map::{self, Map, MapHit, MapLook};
use super::pen::{Pen, mix_rect, ramp};
use super::replay::Comet;
use super::trace::{self, TraceLook};
use super::{Hover, Level, PulsationsV4, PulseView};
use crate::appearance::geometry;
use crate::motion;
use crate::pipelines_v4::thumb::faded;
use crate::pipelines_v4::world::{Camera, Point2, Rect};
use crate::theme;

pub(crate) const SWEEP: Duration = Duration::from_millis(1300);
/// The time flies to a pulse, then its runs become the map.
pub(crate) const APPROACH: Duration = Duration::from_millis(480);
const OPEN: Duration = Duration::from_millis(680);
const CLOSE: Duration = Duration::from_millis(600);
/// And back to where the time was.
pub(crate) const RETURN: Duration = Duration::from_millis(560);
const ENTER: Duration = Duration::from_millis(640);
const LEAVE: Duration = Duration::from_millis(560);
const SLIDE: Duration = Duration::from_millis(480);
const VIEWS: Duration = Duration::from_millis(320);
const GRID_IN: Duration = Duration::from_millis(640);
const GRID_OUT: Duration = Duration::from_millis(560);
/// How long a pulse just closed stays lit.
pub(crate) const RECENT: Duration = Duration::from_millis(3000);
/// The cascade under the pointer needs frames for this long.
const CASCADE: Duration = Duration::from_millis(900);

/// A step on the way to where the developer asked to go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Go {
    /// Out of the run, back to its pulse.
    Leave,
    /// Out of the pulse, back to the lanes or the grid it opened from.
    Close,
    /// Out of the grid.
    CloseGrid,
    Open(String),
    /// From a pulse to another one, or from a run to another of the same pulse.
    Beside(String),
    Enter(String),
    Grid(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Move {
    Fade,
    /// Sideways: 1 when what arrives comes from the right.
    Slide(f32),
    Open,
    Close,
    Enter,
    Leave,
    GridIn,
    GridOut,
}

/// A level as it was when it left.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shot {
    pub(crate) level: Level,
    pub(crate) view: PulseView,
    pub(crate) camera: Camera,
    /// The moment it showed; what leaves no longer moves.
    pub(crate) at: Option<Ms>,
}

#[derive(Debug, Clone)]
pub(crate) struct Turn {
    pub(crate) kind: Move,
    pub(crate) from: Shot,
    pub(crate) since: Instant,
    pub(crate) length: Duration,
}

impl Turn {
    pub(crate) fn new(kind: Move, from: Shot, since: Instant) -> Self {
        let length = match kind {
            _ if motion::reduced_motion() => motion::REDUCED_FADE,
            Move::Fade => VIEWS,
            Move::Slide(_) => SLIDE,
            Move::Open => OPEN,
            Move::Close => CLOSE,
            Move::Enter => ENTER,
            Move::Leave => LEAVE,
            Move::GridIn => GRID_IN,
            Move::GridOut => GRID_OUT,
        };
        Self {
            kind: if motion::reduced_motion() {
                Move::Fade
            } else {
                kind
            },
            from,
            since,
            length,
        }
    }

    pub(crate) fn part(&self, now: Instant) -> f32 {
        let passed = now.saturating_duration_since(self.since).as_secs_f32();
        (passed / self.length.as_secs_f32()).clamp(0.0, 1.0)
    }
}

impl PulsationsV4 {
    pub(crate) fn shot(&self) -> Shot {
        Shot {
            level: self.level.clone(),
            view: self.pulse_view,
            camera: match self.level {
                Level::Inside(_) => self.inside_camera,
                _ => self.map_camera,
            },
            at: matches!(self.level, Level::Pulse(_) | Level::Inside(_))
                .then(|| self.replay.at(self.now())),
        }
    }

    /// One frame of everything that moves. True while there is more to come.
    pub(crate) fn advance(&mut self, at: Instant) -> bool {
        let now = self.now();
        let first = self.pulses.start().unwrap_or(now);
        let width = f64::from(lanes::Layout::width(self.size()));
        let mut more = self.time.step(at, width, first, now);
        if self
            .sweep
            .is_some_and(|since| at.saturating_duration_since(since) >= SWEEP)
        {
            self.sweep = None;
        }
        if self.turn.as_ref().is_some_and(|turn| turn.part(at) >= 1.0) {
            let closed = self.turn.take().map(|turn| turn.from.level);
            if self.level == Level::Lanes
                && matches!(closed, Some(Level::Pulse(_)))
                && let Some((span, _)) = self.saved.take()
            {
                self.time.fly(span.kept(first, now), RETURN, at);
                more = true;
            }
        }
        if self
            .recent
            .as_ref()
            .is_some_and(|(_, since)| at.saturating_duration_since(*since) >= RECENT)
        {
            self.recent = None;
        }
        if let Some(pulse) = self.pulse() {
            let pulse = self.pulses.pulses[pulse].clone();
            if let Some(passed) = self.replay.step(&pulse, at, now) {
                let story = self.story();
                self.comets
                    .extend(Comet::passing(&story, &self.pulses, passed, at));
            }
        }
        self.comets.retain(|comet| comet.part(at) < 1.0);
        more || self.sweep.is_some()
            || self.turn.is_some()
            || self.replay.playing
            || !self.comets.is_empty()
            || self.recent.is_some()
            || self
                .hover_pulse
                .is_some_and(|(_, since)| at.saturating_duration_since(since) < CASCADE)
    }

    /// Something is alive on screen, so it needs a soft tick without a frame for each beat.
    pub(crate) fn beats(&self) -> bool {
        let mut open = self
            .pulses
            .runs
            .iter()
            .filter(|run| run.data.end_ms.is_none());
        open.any(|run| run.state().live())
    }

    pub(crate) fn lanes_layout(&self) -> lanes::Layout {
        lanes::Layout::new(
            &self.pulses,
            &self.shown_lanes(),
            self.size(),
            self.time.span,
        )
    }

    /// Everything the stage paints this frame, apart from the model.
    pub(crate) fn frame(&mut self, at: Instant, branch: Option<String>) -> Frame {
        let grid = match (&self.level, self.turn.as_ref().map(|turn| &turn.from.level)) {
            (Level::Grid(lane), _) | (_, Some(Level::Grid(lane))) => self.grid_of(&lane.clone()),
            _ => None,
        };
        let recent = self
            .recent
            .as_ref()
            .and_then(|(id, _)| self.pulses.run_by_id(id))
            .map(|run| self.pulses.runs[run].pulse);
        let hot = self
            .hover_pulse
            .map(|(pulse, since)| (pulse, at.saturating_duration_since(since).as_secs_f32()));
        let sweep = self.sweep.map_or(1.0, |since| {
            at.saturating_duration_since(since).as_secs_f32() / SWEEP.as_secs_f32()
        });
        Frame {
            lanes: self.lanes_layout(),
            lit: self.lit(),
            pulses: self.pulses.clone(),
            map: self.map.clone(),
            drawings: [
                Some(&self.level),
                self.turn.as_ref().map(|turn| &turn.from.level),
            ]
            .into_iter()
            .flatten()
            .filter_map(|level| match level {
                Level::Inside(id) => Some((id.clone(), self.drawings.get(id)?.clone())),
                _ => None,
            })
            .collect(),
            now: self.now(),
            clock: at,
            beat: self.beat(at),
            size: self.size(),
            shot: self.shot(),
            turn: self.turn.clone(),
            hot,
            recent,
            sweep: if motion::reduced_motion() { 1.0 } else { sweep },
            branch,
            range: match self.drag {
                Some(super::Drag::Range { from, to }) => Some((from, to)),
                _ => None,
            },
            grid,
            grid_branch: self.grid_branch.clone(),
            hover: self.hover.clone().filter(|_| self.turn.is_none()),
            agent: self.agent.clone(),
            comets: self.comets.clone(),
            folded: self.folded.clone(),
            trace_scroll: self.trace_scroll,
            open_height: self.open_height(),
        }
    }
}

/// One frame of the stage: everything it needs, held by the element that paints it.
pub(crate) struct Frame {
    lanes: lanes::Layout,
    lit: Vec<bool>,
    pulses: Rc<Pulses>,
    map: Rc<Map>,
    drawings: Vec<(String, Rc<Drawing>)>,
    now: Ms,
    clock: Instant,
    beat: f32,
    size: Point2,
    shot: Shot,
    turn: Option<Turn>,
    hot: Option<(usize, f32)>,
    recent: Option<usize>,
    sweep: f32,
    branch: Option<String>,
    range: Option<(f32, f32)>,
    grid: Option<Grid>,
    grid_branch: Option<String>,
    hover: Option<Hover>,
    agent: Option<String>,
    comets: Vec<Comet>,
    folded: Rc<HashSet<String>>,
    trace_scroll: f32,
    open_height: f32,
}

impl Frame {
    pub(crate) fn paint(&self, pen: &mut Pen<'_>) {
        let Some(turn) = &self.turn else {
            self.still(pen, &self.shot, 1.0, 0.0);
            return;
        };
        let part = turn.part(self.clock);
        match turn.kind {
            Move::Fade => {
                self.still(pen, &turn.from, 1.0 - part, 0.0);
                self.still(pen, &self.shot, part, 0.0);
            }
            Move::Slide(side) => {
                let eased = motion::ease_in_out_cubic(part);
                let away = side * self.size[0];
                let leaves = 1.0 - ramp(0.3, 1.0, part);
                let arrives = ramp(0.0, 0.7, part);
                self.still(pen, &turn.from, leaves, -away * eased);
                self.still(pen, &self.shot, arrives, away * (1.0 - eased));
            }
            Move::GridIn => self.to_grid(pen, part),
            Move::GridOut => self.to_grid(pen, 1.0 - part),
            Move::Open => self.to_map(pen, &self.shot, part),
            Move::Close => self.to_map(pen, &turn.from, 1.0 - part),
            Move::Enter => self.to_inside(pen, &turn.from, &self.shot, part),
            Move::Leave => self.to_inside(pen, &self.shot, &turn.from, 1.0 - part),
        }
    }

    /// A level at rest, `aside` pixels from its place.
    fn still(&self, pen: &mut Pen<'_>, shot: &Shot, alpha: f32, aside: f32) {
        if alpha <= 0.004 {
            return;
        }
        let origin = pen.origin;
        pen.origin[0] += aside;
        pen.through(alpha, |pen| match &shot.level {
            Level::Lanes => lanes::paint(pen, &self.lanes, &self.look()),
            Level::Grid(_) => self.paint_grid(pen, 1.0),
            Level::Pulse(_) if shot.view == PulseView::Trace => self.paint_trace(pen, shot),
            Level::Pulse(_) => self.paint_map(pen, shot, false),
            Level::Inside(id) => {
                if let (Some(run), Some(drawing)) = (self.pulses.run_by_id(id), self.drawing(id)) {
                    let look = self.inside_look(run, shot);
                    inside::paint(pen, drawing, shot.camera, &look);
                }
            }
        });
        pen.origin = origin;
    }

    fn drawing(&self, id: &str) -> Option<&Drawing> {
        let found = self.drawings.iter().find(|(known, _)| known == id);
        found.map(|(_, drawing)| &**drawing)
    }

    fn look(&self) -> Look<'_> {
        Look {
            pulses: &self.pulses,
            now: self.now,
            lit: &self.lit,
            hot: self.hot,
            recent: self.recent,
            beat: self.beat,
            sweep: self.sweep,
            branch: self.branch.as_deref(),
            range: self.range,
        }
    }

    fn paint_grid(&self, pen: &mut Pen<'_>, part: f32) {
        let Some(grid) = &self.grid else {
            return;
        };
        let hover: Option<&GridHit> = match &self.hover {
            Some(Hover::Grid(hit)) => Some(hit),
            _ => None,
        };
        grid::paint(
            pen,
            &GridLook {
                pulses: &self.pulses,
                grid,
                now: self.now,
                hover,
                branch: self.grid_branch.as_deref(),
                own_branch: self.branch.as_deref(),
                beat: self.beat,
                lanes: &self.lanes,
                part,
                size: self.size,
            },
        );
    }

    fn pulse_of(&self, shot: &Shot) -> Option<usize> {
        let (Level::Pulse(id) | Level::Inside(id)) = &shot.level else {
            return None;
        };
        let run = self.pulses.run_by_id(id)?;
        Some(self.pulses.runs[run].pulse)
    }

    fn map_look<'a>(&'a self, shot: &Shot, pulse: usize, flying: bool) -> MapLook<'a> {
        let hover: Option<&MapHit> = match &self.hover {
            Some(Hover::Map(hit)) => Some(hit),
            _ => None,
        };
        MapLook {
            pulses: &self.pulses,
            pulse: &self.pulses.pulses[pulse],
            at: shot.at.unwrap_or(self.now),
            now: self.now,
            hover,
            comets: &self.comets,
            clock: self.clock,
            beat: self.beat,
            size: self.size,
            flying,
        }
    }

    fn paint_map(&self, pen: &mut Pen<'_>, shot: &Shot, flying: bool) {
        if let Some(pulse) = self.pulse_of(shot) {
            let look = self.map_look(shot, pulse, flying);
            map::paint(pen, &self.map, shot.camera, &look);
        }
    }

    fn trace_layout(&self, pulse: usize) -> trace::Layout {
        trace::Layout::new(
            &self.pulses,
            &self.pulses.pulses[pulse],
            &self.folded,
            self.size,
            self.trace_scroll,
            self.now,
        )
    }

    fn paint_trace(&self, pen: &mut Pen<'_>, shot: &Shot) {
        let Some(pulse) = self.pulse_of(shot) else {
            return;
        };
        let hover: Option<&TraceRow> = match &self.hover {
            Some(Hover::Trace(row)) => Some(row),
            _ => None,
        };
        let look = TraceLook {
            pulses: &self.pulses,
            pulse: &self.pulses.pulses[pulse],
            at: shot.at.unwrap_or(self.now),
            now: self.now,
            hover,
            folded: &self.folded,
        };
        trace::paint(pen, &self.trace_layout(pulse), &look);
    }

    fn inside_look<'a>(&'a self, run: usize, shot: &Shot) -> InsideLook<'a> {
        InsideLook {
            run: &self.pulses.runs[run],
            index: run,
            at: shot.at.unwrap_or(self.now),
            now: self.now,
            selected: self.agent.as_deref(),
            hover: match &self.hover {
                Some(Hover::Block(block)) => Some(block),
                _ => None,
            },
            comets: &self.comets,
            clock: self.clock,
            beat: self.beat,
            size: [self.size[0], self.open_height],
        }
    }

    // -------------------------------------------------------------- the ways between them

    fn to_grid(&self, pen: &mut Pen<'_>, part: f32) {
        pen.through(1.0 - ramp(0.0, 0.55, part), |pen| {
            lanes::paint(pen, &self.lanes, &self.look());
        });
        pen.through(ramp(0.15, 0.85, part), |pen| self.paint_grid(pen, part));
    }

    /// Each pulse of the chain becomes the pipeline it belongs to, where the map has it.
    fn to_map(&self, pen: &mut Pen<'_>, shot: &Shot, part: f32) {
        let Some(pulse) = self.pulse_of(shot) else {
            return;
        };
        let eased = motion::ease_in_out_cubic(((part - 0.1) / 0.9).clamp(0.0, 1.0));
        pen.through(1.0 - ramp(0.08, 0.62, part), |pen| {
            lanes::paint(pen, &self.lanes, &self.look());
        });
        pen.through(map::arrival(part), |pen| self.paint_map(pen, shot, true));
        let look = self.map_look(shot, pulse, true);
        let mut seen: Vec<usize> = Vec::new();
        for index in &self.pulses.pulses[pulse].runs {
            let run = &self.pulses.runs[*index];
            if seen.contains(&run.lane) {
                continue;
            }
            seen.push(run.lane);
            let Some(to) = self.map.tile_box(run.lane, shot.camera) else {
                continue;
            };
            let from = self.lanes.pulse_box(run, self.now).unwrap_or(to);
            let place = mix_rect(from, to, eased);
            pen.through(ramp(0.12, 0.5, part), |pen| {
                pen.layer(place.inflated(3.0), |pen| {
                    pen.frame(
                        place,
                        3.0 + (geometry::card_radius(12.0) - 3.0) * shot.camera.k * eased,
                        faded(theme::surface(), ramp(0.1, 0.6, part)),
                        1.2,
                        faded(theme::text(), 0.55),
                        false,
                    );
                });
            });
            if eased > 0.45
                && let Some(tile) = self.map.tiles.iter().find(|t| t.lane == Some(run.lane))
            {
                pen.through(ramp(0.45, 1.0, eased), |pen| {
                    map::paint_tile(pen, tile, Some(*index), place, &look);
                });
            }
        }
    }

    /// A pipeline of the map, or a row of the trace, opens into its drawing.
    fn to_inside(&self, pen: &mut Pen<'_>, outer: &Shot, inner: &Shot, part: f32) {
        let Level::Inside(id) = &inner.level else {
            return;
        };
        let (Some(run), Some(drawing)) = (self.pulses.run_by_id(id), self.drawing(id)) else {
            return;
        };
        let eased = motion::ease_in_out_cubic(part);
        self.still(pen, outer, 1.0 - ramp(0.0, 0.55, part), 0.0);
        let lane = self.pulses.runs[run].lane;
        let area = Rect::new(
            16.0,
            50.0,
            self.size[0] - 32.0,
            (self.open_height - 124.0).max(80.0),
        );
        let tile = self.map.tiles.iter().find(|tile| tile.lane == Some(lane));
        let from = match outer.view {
            PulseView::Map => tile.map(|tile| outer.camera.rect(tile.rect)),
            PulseView::Trace => self
                .pulse_of(outer)
                .and_then(|pulse| self.trace_layout(pulse).run_box(run)),
        }
        .unwrap_or(area);
        let frame = mix_rect(from, area, eased);
        pen.through(1.0 - ramp(0.5, 1.0, part), |pen| {
            pen.layer(frame.inflated(2.0), |pen| {
                pen.frame(
                    frame,
                    geometry::card_radius(12.0),
                    faded(theme::surface(), 0.9),
                    1.2,
                    faded(theme::text(), 0.5),
                    false,
                );
            });
        });
        // Each block grows from its icon in the thumbnail, or from the row.
        let start = |block: &Block| -> Rect {
            let icon = tile
                .filter(|_| outer.view == PulseView::Map)
                .and_then(|tile| {
                    let nodes = &tile.view.graph.nodes;
                    let index = nodes.iter().position(|node| node.id == block.id)?;
                    let [x, y] = tile.view.thumbnail.centers[index];
                    let k = outer.camera.k;
                    let radius = tile.view.thumbnail.radius * k;
                    Some(Rect::new(
                        from.x + x * k - radius,
                        from.y + y * k - radius,
                        radius * 2.0,
                        radius * 2.0,
                    ))
                });
            icon.unwrap_or(Rect::new(from.x + from.w * 0.3, from.y, 12.0, from.h))
        };
        let look = self.inside_look(run, inner);
        pen.through(ramp(0.0, 0.25, part), |pen| {
            for block in &drawing.blocks {
                let place = mix_rect(start(block), inner.camera.rect(block.rect), eased);
                inside::paint_block(pen, block, place, &look, ramp(0.55, 1.0, part));
            }
        });
        pen.through(ramp(0.8, 1.0, part), |pen| {
            inside::paint(pen, drawing, inner.camera, &look);
        });
    }
}

/// The moment of the story the replay is at: what the `History` tab marks.
pub(crate) fn current_moment(story: &[Moment], at: Ms) -> Option<usize> {
    story.iter().rposition(|moment| moment.at <= at + 200)
}
