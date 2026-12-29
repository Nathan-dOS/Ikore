//! The map with the pulse (`N204`): the pipelines where the `Pipelines` screen has them
//! (`N182`), the path of the pulse numbered and lit as the replay reaches it, and the state of
//! every agent in its thumbnail. It is only to look at.

use std::rc::Rc;

use ikore_core::persistence_service::RunLinkKind;

use super::history::{Ms, Pulse, Pulses, SECOND, State, agent_at, last_end};
use super::lanes::{alive, ink_of};
use super::pen::{Align, Ink, Pen, cut_curve, ramp};
use super::replay::{Comet, Course, paint_comet};
use crate::appearance::{geometry, profiles};
use crate::pipelines_v4::InterPipelineArrow;
use crate::pipelines_v4::stage::TileView;
use crate::pipelines_v4::thumb::{faded, paint_grid};
use crate::pipelines_v4::world::{
    Camera, EdgeKind, NodeShape, Point2, Rect, TILE_WIDTH, curve_direction, tile_arrows,
};
use crate::theme;

/// Room for the bars over the map, and for the replay under it.
const TOP: f32 = 54.0;
const BOTTOM: f32 = 84.0;
/// The arrows to the pulse before and after stand on each side.
const SIDE: f32 = 50.0;
/// The gaps between the pipelines: closer than on `Pipelines`, so each one is bigger here.
pub(crate) const GAP: Point2 = [96.0, 84.0];
const CLOSEST: f32 = 1.15;
/// Pulses at the foot of a tile.
const LAST: usize = 9;

/// A pipeline or a drawing on the map.
#[derive(Clone)]
pub(crate) struct MapTile {
    pub(crate) id: String,
    pub(crate) title: String,
    /// The lane of its runs; a drawing has none.
    pub(crate) lane: Option<usize>,
    pub(crate) rect: Rect,
    pub(crate) view: Rc<TileView>,
    /// What each block of `view` is called.
    pub(crate) names: Vec<String>,
}

/// The pipelines and the connections between them, where they are.
#[derive(Clone, Default)]
pub(crate) struct Map {
    pub(crate) tiles: Vec<MapTile>,
    pub(crate) arrows: Vec<InterPipelineArrow>,
}

/// What is under the pointer on the map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MapHit {
    /// A pipeline of the pulse.
    Run(usize),
    /// One that took no part in it.
    Other(usize),
    /// An agent of a run.
    Agent { run: usize, agent: String },
}

impl Map {
    fn tile_of_lane(&self, lane: usize) -> Option<&MapTile> {
        self.tiles.iter().find(|tile| tile.lane == Some(lane))
    }

    /// The camera that shows every pipeline of a pulse.
    pub(crate) fn camera(&self, pulses: &Pulses, pulse: &Pulse, size: Point2) -> Camera {
        let rects = pulse
            .runs
            .iter()
            .filter_map(|run| self.tile_of_lane(pulses.runs[*run].lane))
            .map(|tile| tile.rect);
        let area = Rect::bounding(rects)
            .or_else(|| Rect::bounding(self.tiles.iter().map(|tile| tile.rect)))
            .unwrap_or(Rect::new(0.0, 0.0, 1.0, 1.0));
        let area = Rect::new(area.x - 6.0, area.y - 24.0, area.w + 12.0, area.h + 48.0);
        let (width, height) = (
            (size[0] - SIDE * 2.0).max(120.0),
            (size[1] - TOP - BOTTOM).max(120.0),
        );
        let k = (width / area.w).min(height / area.h).min(CLOSEST);
        // When every pipeline fits as well, the map does not move from one pulse to the next.
        let whole = Rect::bounding(self.tiles.iter().map(|tile| tile.rect)).unwrap_or(area);
        let [x, y] = area.center();
        let [all_x, all_y] = whole.center();
        let x = if whole.w * k <= width { all_x } else { x };
        let y = if (whole.h + 30.0) * k <= height {
            all_y
        } else {
            y
        };
        Camera {
            x: size[0] * 0.5 - x * k,
            y: TOP + height * 0.5 - y * k,
            k,
        }
    }

    pub(crate) fn tile_box(&self, lane: usize, camera: Camera) -> Option<Rect> {
        self.tile_of_lane(lane).map(|tile| camera.rect(tile.rect))
    }

    /// The run of a pipeline in a pulse; a question to an agent is not one of its own.
    fn run_in(pulses: &Pulses, pulse: &Pulse, lane: Option<usize>) -> Option<usize> {
        let own = |run: &&usize| {
            let origin = pulses.runs[**run].data.origin.as_ref();
            Some(pulses.runs[**run].lane) == lane
                && origin.is_none_or(|origin| origin.kind != RunLinkKind::Consultation)
        };
        pulse.runs.iter().find(own).copied()
    }

    pub(crate) fn hit(
        &self,
        pulses: &Pulses,
        pulse: &Pulse,
        camera: Camera,
        at: Point2,
    ) -> Option<MapHit> {
        let (index, tile) = self
            .tiles
            .iter()
            .enumerate()
            .find(|(_, tile)| camera.rect(tile.rect).contains(at))?;
        let Some(run) = Self::run_in(pulses, pulse, tile.lane) else {
            return Some(MapHit::Other(index));
        };
        let reach = (tile.view.thumbnail.radius * camera.k).max(5.0) + 3.0;
        let near = tile
            .view
            .graph
            .nodes
            .iter()
            .zip(&tile.view.thumbnail.centers)
            .filter(|(node, _)| node.shape != NodeShape::Action)
            .find(|(_, centre)| {
                let [x, y] = camera.point([tile.rect.x + centre[0], tile.rect.y + centre[1]]);
                (at[0] - x).hypot(at[1] - y) <= reach
            });
        Some(match near {
            Some((node, _)) => MapHit::Agent {
                run,
                agent: node.id.clone(),
            },
            None => MapHit::Run(run),
        })
    }
}

pub(crate) struct MapLook<'a> {
    pub(crate) pulses: &'a Pulses,
    pub(crate) pulse: &'a Pulse,
    /// The moment of the replay.
    pub(crate) at: Ms,
    pub(crate) now: Ms,
    pub(crate) hover: Option<&'a MapHit>,
    pub(crate) comets: &'a [Comet],
    pub(crate) clock: std::time::Instant,
    pub(crate) beat: f32,
    pub(crate) size: Point2,
    /// The tiles of these runs are drawn by the flight that brings them.
    pub(crate) flying: bool,
}

pub(crate) fn paint(pen: &mut Pen<'_>, map: &Map, camera: Camera, look: &MapLook<'_>) {
    if pen.alpha <= 0.004 {
        return;
    }
    let screen = Rect::new(0.0, 0.0, look.size[0], look.size[1]);
    if pen.alpha > 0.5 {
        let area = gpui::Bounds::new(
            gpui::point(gpui::px(pen.origin[0]), gpui::px(pen.origin[1])),
            gpui::size(gpui::px(look.size[0]), gpui::px(look.size[1])),
        );
        paint_grid(pen.window, area, camera);
    }
    pen.layer(screen, |pen| links(pen, map, camera, look));
    for tile in &map.tiles {
        let run = Map::run_in(look.pulses, look.pulse, tile.lane);
        let on_screen = camera.rect(tile.rect);
        if (look.flying && run.is_some()) || !on_screen.intersects(screen) {
            continue;
        }
        paint_tile(pen, tile, run, on_screen, look);
    }
}

/// The curve of a connection on the screen, and where it was seen to be fired.
fn links(pen: &mut Pen<'_>, map: &Map, camera: Camera, look: &MapLook<'_>) {
    let boxes = map
        .tiles
        .iter()
        .map(|tile| (tile.id.clone(), camera.rect(tile.rect)))
        .collect();
    let lane = |id: &str| {
        let tile = map.tiles.iter().find(|tile| tile.id == id);
        tile.and_then(|tile| tile.lane)
    };
    for arrow in tile_arrows(&map.arrows, &boxes) {
        let link = &map.arrows[arrow.index];
        let (from, to) = (lane(&link.from_pipeline_id), lane(&link.to_pipeline_id));
        let quiet = faded(theme::text_muted(), 0.34);
        pen.curve(arrow.curve, 1.2, quiet, None);
        pen.head(
            arrow.curve[3],
            curve_direction(&arrow.curve, 1.0),
            8.0,
            faded(theme::text_muted(), 0.5),
        );
        let child = look
            .pulse
            .runs
            .iter()
            .map(|run| &look.pulses.runs[*run])
            .find(|run| {
                Some(run.lane) == to
                    && run
                        .parent
                        .is_some_and(|parent| Some(look.pulses.runs[parent].lane) == from)
            });
        let Some(origin) = child.and_then(|run| run.data.origin.as_ref()) else {
            continue;
        };
        if origin.fired_ms <= look.at {
            // It lights up along the way as the replay passes it.
            let length = look.pulse.end.unwrap_or(look.now) - look.pulse.start;
            let slow = (20 * SECOND).max(length * 3 / 100) as f32;
            let grown = ((look.at - origin.fired_ms) as f32 / slow).clamp(0.02, 1.0);
            pen.curve(cut_curve(arrow.curve, grown), 2.2, theme::text(), None);
            if grown >= 1.0 {
                pen.head(
                    arrow.curve[3],
                    curve_direction(&arrow.curve, 1.0),
                    10.0,
                    theme::text(),
                );
            }
        }
        if origin.returned_ms.is_some_and(|back| back <= look.at) {
            let [a, b, c, d] = arrow.curve;
            let aside = |[x, y]: Point2| [x + 6.0, y + 7.0];
            let back = [aside(d), aside(c), aside(b), aside(a)];
            let color = faded(theme::text(), 0.75);
            pen.curve(back, 1.6, color, Some([4.0, 3.0]));
            pen.head(back[3], curve_direction(&back, 1.0), 8.0, color);
        }
    }
    for comet in look.comets {
        let Course::Link { from, to } = comet.course else {
            continue;
        };
        let found = tile_arrows(&map.arrows, &boxes).into_iter().find(|arrow| {
            let link = &map.arrows[arrow.index];
            lane(&link.from_pipeline_id) == Some(from) && lane(&link.to_pipeline_id) == Some(to)
        });
        if let Some(arrow) = found {
            paint_comet(pen, &arrow.curve, comet.part(look.clock));
        }
    }
}

/// One pipeline on the map, at `on_screen`: its frame, its agents and its last pulses.
pub(crate) fn paint_tile(
    pen: &mut Pen<'_>,
    tile: &MapTile,
    run: Option<usize>,
    on_screen: Rect,
    look: &MapLook<'_>,
) {
    let k = on_screen.w / TILE_WIDTH;
    let presence = if run.is_some() { 1.0 } else { 0.42 };
    let v4 = profiles::active().is_v4();
    pen.through(presence, |pen| {
        let area = on_screen.inflated(8.0);
        pen.layer(area, |pen| {
            let radius = if profiles::active().is_v4() {
                (14.0 * k).clamp(5.0, 14.0)
            } else {
                let base = geometry::card_radius(14.0);
                (base * k).clamp((base * 0.35).min(5.0), base)
            };
            let Some(index) = run else {
                pen.frame(
                    on_screen,
                    radius,
                    theme::surface(),
                    1.0,
                    theme::border_strong(),
                    true,
                );
                if v4 {
                    idle_name(pen, tile, on_screen, k, theme::text_muted());
                }
                return;
            };
            let run = &look.pulses.runs[index];
            let state = run.state_at(look.at);
            let hovered = matches!(look.hover, Some(MapHit::Run(hovered)) if *hovered == index);
            if state.live() {
                pen.outline(
                    on_screen.inflated(3.0),
                    radius + 3.0,
                    3.0,
                    faded(ink_of(state), 0.25 + 0.3 * look.beat),
                );
            }
            let edge = if hovered {
                theme::text()
            } else if state == State::Idle {
                faded(theme::text_muted(), 0.55)
            } else {
                faded(theme::text(), 0.5)
            };
            pen.frame(
                on_screen,
                radius,
                theme::surface(),
                if hovered { 1.8 } else { 1.2 },
                edge,
                state == State::Idle,
            );
            head(pen, on_screen, k, run, state, look.beat);
        });
        // The lines of the drawing, then its agents over them.
        pen.layer(area, |pen| handoffs(pen, tile, run, on_screen, k, look));
        pen.layer(area, |pen| agents(pen, tile, run, on_screen, k, look));
        if on_screen.h > 110.0 {
            pen.layer(area, |pen| last_pulses(pen, tile, run, on_screen, k, look));
        }
    });
    // What did not run in this pulse is quiet, and its name can still be read.
    if run.is_none() && !v4 {
        idle_name(pen, tile, on_screen, k, theme::text_subtle());
    }
}

fn idle_name(pen: &mut Pen<'_>, tile: &MapTile, on_screen: Rect, k: f32, ink: gpui::Rgba) {
    pen.write(
        &tile.title,
        [on_screen.x + 14.0 * k, on_screen.y + 24.0 * k],
        Ink::new(letters(13.0 * k).max(10.5), ink),
        Align::Left,
        Some(on_screen.w - 28.0 * k),
    );
}

/// Letters keep to half points, so a flight does not draw a new size on every frame.
pub(crate) fn letters(size: f32) -> f32 {
    ((size * 2.0).round() * 0.5).clamp(8.0, 14.0)
}

/// Where the name of a run begins, after its number in the chain.
fn number_right(tile: Rect, k: f32) -> f32 {
    tile.x + 20.0 * k + (10.0 * k).max(6.5) + 6.0
}

pub(crate) fn order_disc_colors(reached: bool) -> (gpui::Rgba, gpui::Rgba) {
    let v4 = profiles::active().is_v4();
    if v4 {
        let fill = if reached {
            theme::accent()
        } else {
            faded(theme::text_muted(), 0.6)
        };
        return (fill, theme::surface());
    }
    if reached {
        (theme::accent(), theme::on_accent())
    } else {
        (theme::text_muted(), theme::surface())
    }
}

fn head(pen: &mut Pen<'_>, tile: Rect, k: f32, run: &super::history::Run, state: State, beat: f32) {
    let middle = tile.y + 22.0 * k;
    let number = [tile.x + 20.0 * k, middle];
    let (disc_fill, disc_ink) = order_disc_colors(state != State::Idle);
    pen.disc(number, (10.0 * k).max(6.5), disc_fill);
    let ink = Ink::new(letters(11.0 * k), disc_ink).strong();
    pen.write(
        &run.order.to_string(),
        [number[0], middle + ink.size * 0.36],
        ink,
        Align::Centre,
        None,
    );
    let mark = (6.0 * k).max(4.0);
    // What is alive has a halo, and it stays inside the frame.
    let halo = if state.live() { 4.0 } else { 0.0 };
    let right = tile.right() - (18.0 * k).max(mark + halo + 3.0);
    let words_right = right - mark - 5.0 - halo * 0.8;
    glyph(pen, state, [right, middle], mark, beat);
    let ink = Ink::new(letters(13.5 * k).max(10.5), theme::text()).strong();
    let small = Ink::new(letters(11.5 * k).max(10.0), theme::text_muted()).mono();
    let number = format!("#{}", run.data.number);
    let wide = pen.measure(&number, small);
    let left = number_right(tile, k);
    let y = middle + ink.size * 0.34;
    let mut room = words_right - left;
    // The words of a state give way to the name: its mark already says it.
    let said = Ink::new(
        letters(11.5 * k).max(10.0),
        match state {
            State::Idle => theme::text_subtle(),
            State::Done => theme::text_muted(),
            state => theme::words(ink_of(state)),
        },
    );
    let whole = pen.measure(&run.data.pipeline_name, ink) + 5.0 + wide;
    let words = pen.measure(state.words(), said);
    if whole + 6.0 + words <= room {
        let at = [words_right, middle + said.size * 0.34];
        pen.write(state.words(), at, said, Align::Right, None);
        room -= words + 6.0;
    }
    let name = pen.write(
        &run.data.pipeline_name,
        [left, y],
        ink,
        Align::Left,
        Some((room - wide - 5.0).max(24.0)),
    );
    pen.write(&number, [left + name + 5.0, y], small, Align::Left, None);
}

/// The mark of a state, drawn: the same shapes as the icons of the panel.
pub(crate) fn glyph(pen: &mut Pen<'_>, state: State, at: Point2, radius: f32, beat: f32) {
    match state {
        State::Done => pen.tick(at, radius, 1.8, theme::success()),
        State::Failed => {
            pen.ring(at, radius, 1.4, theme::danger());
            pen.cross(at, radius * 0.4, 1.5, theme::danger());
        }
        State::Cancelled => {
            pen.ring(at, radius * 0.85, 1.4, theme::gray());
            let reach = radius * 0.5;
            pen.stroke(
                &[
                    [at[0] - reach, at[1] + reach],
                    [at[0] + reach, at[1] - reach],
                ],
                1.4,
                theme::gray(),
            );
        }
        State::Idle | State::Queued => pen.ring(at, radius * 0.8, 1.2, theme::text_subtle()),
        // Told apart from what runs without its colour: the same mark as the lists have.
        State::NeedsYou => {
            let color = ink_of(state);
            pen.disc(at, radius + 1.0 + 2.0 * beat, faded(color, 0.3));
            pen.disc(at, radius, color);
            let ink = Ink::new((radius * 1.7).clamp(6.5, 11.0), theme::surface()).strong();
            pen.write(
                "?",
                [at[0], at[1] + ink.size * 0.36],
                ink,
                Align::Centre,
                None,
            );
        }
        State::WaitingQuota => {
            let color = ink_of(state);
            pen.ring(at, radius * 0.9, 1.4, color);
            let [x, y] = at;
            let hands = [[x, y - radius * 0.5], [x, y], [x + radius * 0.4, y]];
            pen.stroke(&hands, 1.2, color);
        }
        live => alive(pen, at, radius * 0.6, ink_of(live), beat),
    }
}

/// Whether a block of the drawing took part in the version this run used.
fn takes_part(run: Option<&super::history::Run>, id: &str) -> bool {
    run.is_none_or(|run| {
        run.data.roster.is_empty()
            || run.data.roster.iter().any(|known| known == id)
            || run.agent(id).is_some()
    })
}

fn handoffs(
    pen: &mut Pen<'_>,
    tile: &MapTile,
    run: Option<usize>,
    on_screen: Rect,
    k: f32,
    look: &MapLook<'_>,
) {
    let place = |[x, y]: Point2| [on_screen.x + x * k, on_screen.y + y * k];
    let run_data = run.map(|run| &look.pulses.runs[run]);
    let view = &tile.view;
    for (edge, drawn) in view.graph.edges.iter().zip(&view.thumbnail.edges) {
        let (from, to) = (&view.graph.nodes[edge.from], &view.graph.nodes[edge.to]);
        let agent = |node: &str| run_data.and_then(|run| run.agent(node));
        let lit = agent(&from.id).is_some_and(|agent| {
            last_end(agent).is_some_and(|end| end <= look.at)
                && agent_at(agent, look.at) != State::Failed
        });
        let question = drawn.kind == EdgeKind::Consultation;
        let asked = question
            && agent(&from.id).is_some_and(|agent| {
                use ikore_core::persistence_service::WaitFor;
                agent
                    .waits
                    .iter()
                    .any(|wait| wait.wait == WaitFor::Call && wait.start_ms <= look.at)
            });
        let color = match (question, asked, lit) {
            (true, true, _) => theme::purple(),
            (true, false, _) => faded(theme::purple(), 0.4),
            (false, _, true) => faded(theme::text(), 0.72),
            _ => faded(theme::text_muted(), 0.34),
        };
        if !takes_part(run_data, &from.id) || !takes_part(run_data, &to.id) {
            continue;
        }
        let curve = drawn.curve.map(place);
        let width = if lit || asked { 1.6 } else { 1.1 };
        pen.curve(curve, width, color, question.then_some([3.0, 2.6]));
        for comet in look.comets {
            let passes = matches!(
                &comet.course,
                Course::Handoff { run: known, agent } if Some(*known) == run && *agent == from.id
            );
            if passes && !question {
                paint_comet(pen, &curve, comet.part(look.clock));
            }
        }
    }
}

fn agents(
    pen: &mut Pen<'_>,
    tile: &MapTile,
    run: Option<usize>,
    on_screen: Rect,
    k: f32,
    look: &MapLook<'_>,
) {
    let place = |[x, y]: Point2| [on_screen.x + x * k, on_screen.y + y * k];
    let run_data = run.map(|run| &look.pulses.runs[run]);
    let view = &tile.view;
    let radius = (view.thumbnail.radius * 1.12 * k).max(4.4);
    let state_of = |id: &str| {
        run_data
            .and_then(|run| run.agent(id))
            .map_or(State::Idle, |agent| agent_at(agent, look.at))
    };
    // How far the nearest agent on each side is: the names only take the room there is.
    let centres = &view.thumbnail.centers;
    for (index, (node, centre)) in view.graph.nodes.iter().zip(centres).enumerate() {
        if !takes_part(run_data, &node.id) {
            continue;
        }
        let state = state_of(&node.id);
        let at = place(*centre);
        let fill = match state {
            State::Idle => theme::surface(),
            State::Done => theme::mix(theme::text(), theme::surface(), 0.82),
            State::Cancelled => theme::mix(theme::gray(), theme::surface(), 0.55),
            state => ink_of(state),
        };
        let edge = if state == State::Idle {
            faded(theme::text_muted(), 0.6)
        } else {
            fill
        };
        if state.live() {
            pen.disc(
                at,
                radius + 3.0 + 2.0 * look.beat,
                faded(ink_of(state), 0.2 + 0.2 * look.beat),
            );
        }
        let square = Rect::new(
            at[0] - radius,
            at[1] - radius * 0.85,
            radius * 2.0,
            radius * 1.7,
        );
        match node.shape {
            NodeShape::Action => pen.frame(square, radius * 0.35, fill, 1.2, edge, false),
            NodeShape::Agent | NodeShape::Checkpoint => {
                let circle = Rect::new(at[0] - radius, at[1] - radius, radius * 2.0, radius * 2.0);
                pen.frame(circle, radius, fill, 1.2, edge, false);
                if node.shape == NodeShape::Checkpoint {
                    // A checkpoint has a second ring, so it is told apart without a colour.
                    let ring = if state == State::Idle {
                        faded(theme::text_muted(), 0.45)
                    } else {
                        faded(edge, 0.7)
                    };
                    pen.ring(at, radius + 2.6, 1.0, ring);
                }
            }
        }
        let hovered = matches!(
            look.hover,
            Some(MapHit::Agent { run: hovered, agent })
                if Some(*hovered) == run && *agent == node.id
        );
        if hovered {
            pen.ring(at, radius + 5.0, 1.6, theme::accent());
        }
        let agent = run_data.and_then(|run| run.agent(&node.id));
        let known = tile.names.get(index).map_or("", String::as_str);
        let name = agent.map_or(known, |agent| agent.name.as_str());
        let aside = centres
            .iter()
            .filter(|other| {
                (other[1] - centre[1]).abs() < 26.0 && (other[0] - centre[0]).abs() > 1.0
            })
            .map(|other| (other[0] - centre[0]).abs())
            .fold(TILE_WIDTH * 0.42, f32::min);
        let room = aside * k - 4.0;
        if k > 0.45 && room > 26.0 {
            let ink = Ink::new(
                letters(10.5 * k).max(9.5),
                if state == State::Idle {
                    theme::text_subtle()
                } else {
                    theme::text_muted()
                },
            );
            // Under its agent, or over it when another one is right below.
            let taken = radius * 2.0 + ink.size + 6.0;
            let below = centres.iter().any(|other| {
                (other[0] - centre[0]).abs() * k < room
                    && other[1] > centre[1] + 1.0
                    && (other[1] - centre[1]) * k < taken
            });
            let y = if below {
                at[1] - radius - 5.0
            } else {
                at[1] + radius + ink.size + 4.0
            };
            pen.write(name, [at[0], y], ink, Align::Centre, Some(room));
        }
    }
}

/// The last pulses of a pipeline at the foot of its tile; the one on screen is lit.
fn last_pulses(
    pen: &mut Pen<'_>,
    tile: &MapTile,
    run: Option<usize>,
    on_screen: Rect,
    k: f32,
    look: &MapLook<'_>,
) {
    let Some(lane) = tile.lane else {
        return;
    };
    let all: Vec<_> = look.pulses.runs_of_lane(lane).collect();
    if all.is_empty() {
        return;
    }
    // The last ones, or those around the one on screen when it is older.
    let own = run.map(|run| &look.pulses.runs[run].data.id);
    let place = all.iter().position(|known| Some(&known.data.id) == own);
    let end = place.map_or(all.len(), |own| (own + 1 + LAST / 2).max(LAST));
    let end = end.min(all.len());
    let last = &all[end.saturating_sub(LAST)..end];
    let (left, right) = (on_screen.x + 16.0 * k, on_screen.right() - 16.0 * k);
    let base = on_screen.bottom() - 10.0 * k;
    pen.fill(
        Rect::new(left, base, right - left, 1.0),
        faded(theme::text_muted(), 0.3),
    );
    let step = (right - left) / last.len() as f32;
    for (index, known) in last.iter().enumerate() {
        let x = left + (index as f32 + 0.5) * step;
        let height = (3.0 + 1.9 * known.height() as f32) * k;
        let own = own == Some(&known.data.id);
        let (width, color) = if own {
            (1.8, theme::accent())
        } else if known.state() == State::Failed {
            (1.2, theme::danger())
        } else {
            (1.1, faded(theme::text(), 0.55))
        };
        let foot = 2.2 * k;
        pen.stroke(
            &[[x - foot, base], [x, base - height], [x + foot, base]],
            width,
            color,
        );
    }
}

/// How much of the map shows while the pulses fly to it.
pub(crate) fn arrival(part: f32) -> f32 {
    ramp(0.4, 1.0, part)
}
