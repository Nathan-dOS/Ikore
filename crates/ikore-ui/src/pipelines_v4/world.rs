//! Geometry of the `Pipelines` world (`N171`, `N172`, `N175`), ported from
//! `Prototipo-v4-Pipelines.html`: every pipeline or drawing is one tile of a grid, its blocks
//! live inside the tile at a small inner scale, and a single camera flies over all of it. The
//! screen never swaps modes: far away a tile shows its icon thumbnail, close by the same place
//! shows the blocks.
//!
//! Nothing here touches GPUI: the view asks for rectangles and curves and paints them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use ikore_contracts::pipeline_file::{LinkKind, PipelineFileV1};

use super::{InterPipelineArrow, NodeRuntimeView, PipelinesLocalLayout};
use crate::motion;

pub(crate) const GRID_COLUMNS: usize = 3;
pub(crate) const TILE_WIDTH: f32 = 360.0;
pub(crate) const TILE_HEIGHT: f32 = 250.0;
/// Height of a tile the fixed-size header covers in the overview.
pub(crate) const TILE_HEAD: f32 = 46.0;
const TILE_GAP_X: f32 = 150.0;
const TILE_GAP_Y: f32 = 120.0;
const TILE_PADDING: f32 = 14.0;
/// Space kept around the blocks inside their tile, in block units.
const CONTENT_MARGIN: f32 = 40.0;
const MAX_INNER_SCALE: f32 = 0.32;

pub(crate) const AGENT_WIDTH: f32 = 224.0;
pub(crate) const AGENT_HEIGHT: f32 = 104.0;
pub(crate) const ACTION_WIDTH: f32 = 176.0;
pub(crate) const ACTION_HEIGHT: f32 = 82.0;

/// Effective block scale where the thumbnail starts and finishes turning into blocks.
const DETAIL_FROM: f32 = 0.2;
const DETAIL_FULL: f32 = 0.3;
/// Block scale a pipeline opens at: never smaller than readable, never larger than life size.
const MIN_FOCUS_SCALE: f32 = 0.72;
const MAX_FOCUS_SCALE: f32 = 0.95;
/// It opens a little smaller when that is what keeps every row clear of the floating bars.
const MIN_FOCUS_SCALE_TALL: f32 = 0.62;
const MIN_ZOOM: f32 = 0.18;
const MAX_ZOOM: f32 = 6.0;
/// Room the floating toolbar, legend and zoom box take around the overview.
const OVERVIEW_TOP: f32 = 60.0;
const OVERVIEW_BOTTOM: f32 = 62.0;
/// Below this width the legend takes a second line.
const LEGEND_ONE_LINE: f32 = 1040.0;
const LEGEND_LINE: f32 = 34.0;
const OVERVIEW_SIDE: f32 = 36.0;

pub(crate) type Point2 = [f32; 2];

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Rect {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
}

impl Rect {
    pub(crate) fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub(crate) fn center(self) -> Point2 {
        [self.x + self.w * 0.5, self.y + self.h * 0.5]
    }

    pub(crate) fn right(self) -> f32 {
        self.x + self.w
    }

    pub(crate) fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub(crate) fn intersects(self, other: Rect) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    pub(crate) fn contains(self, point: Point2) -> bool {
        point[0] >= self.x
            && point[0] < self.right()
            && point[1] >= self.y
            && point[1] < self.bottom()
    }

    pub(crate) fn inflated(self, by: f32) -> Rect {
        Rect::new(
            self.x - by,
            self.y - by,
            self.w + 2.0 * by,
            self.h + 2.0 * by,
        )
    }

    fn union(self, other: Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Rect::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }

    pub(crate) fn bounding(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
        rects.into_iter().reduce(Rect::union)
    }
}

/// `screen = world * k + [x, y]`, relative to the canvas area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Camera {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) k: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            x: OVERVIEW_SIDE,
            y: OVERVIEW_TOP,
            k: 1.0,
        }
    }
}

impl Camera {
    pub(crate) fn point(self, world: Point2) -> Point2 {
        [world[0] * self.k + self.x, world[1] * self.k + self.y]
    }

    pub(crate) fn rect(self, world: Rect) -> Rect {
        let [x, y] = self.point([world.x, world.y]);
        Rect::new(x, y, world.w * self.k, world.h * self.k)
    }

    pub(crate) fn world(self, screen: Point2) -> Point2 {
        [(screen[0] - self.x) / self.k, (screen[1] - self.y) / self.k]
    }

    /// Zooms by `factor` keeping the world point under `anchor` where it is.
    pub(crate) fn zoomed_at(self, factor: f32, anchor: Point2) -> Self {
        let world = self.world(anchor);
        let k = (self.k * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        Self {
            k,
            x: anchor[0] - world[0] * k,
            y: anchor[1] - world[1] * k,
        }
    }

    fn centred_on(world: Point2, k: f32, viewport: Point2, offset_y: f32) -> Self {
        Self {
            k,
            x: viewport[0] * 0.5 - world[0] * k,
            y: (viewport[1] + offset_y) * 0.5 - world[1] * k,
        }
    }
}

/// Where a tile's content sits inside it: `tile = content * s + [tx, ty]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct InnerTransform {
    pub(crate) s: f32,
    pub(crate) tx: f32,
    pub(crate) ty: f32,
}

impl InnerTransform {
    pub(crate) fn fit(content: Rect) -> Self {
        let width = TILE_WIDTH - 2.0 * TILE_PADDING;
        let height = TILE_HEIGHT - TILE_HEAD - TILE_PADDING;
        let framed = content.inflated(CONTENT_MARGIN);
        let s = (width / framed.w)
            .min(height / framed.h)
            .min(MAX_INNER_SCALE);
        Self {
            s,
            tx: TILE_PADDING + (width - framed.w * s) * 0.5 - framed.x * s,
            ty: TILE_HEAD + (height - framed.h * s) * 0.5 - framed.y * s,
        }
    }

    pub(crate) fn point(self, content: Point2) -> Point2 {
        [content[0] * self.s + self.tx, content[1] * self.s + self.ty]
    }
}

/// Maps a tile's content straight to the canvas area at the current camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Projection {
    /// Pixels per content unit: the scale of every block size and font.
    pub(crate) scale: f32,
    pub(crate) origin: Point2,
}

impl Projection {
    pub(crate) fn new(camera: Camera, tile: Rect, inner: InnerTransform) -> Self {
        Self {
            scale: camera.k * inner.s,
            origin: camera.point([tile.x + inner.tx, tile.y + inner.ty]),
        }
    }

    pub(crate) fn point(self, content: Point2) -> Point2 {
        [
            content[0] * self.scale + self.origin[0],
            content[1] * self.scale + self.origin[1],
        ]
    }

    pub(crate) fn rect(self, content: Rect) -> Rect {
        let [x, y] = self.point([content.x, content.y]);
        Rect::new(x, y, content.w * self.scale, content.h * self.scale)
    }
}

/// Opacity of the blocks at an effective scale; the thumbnail takes the rest.
pub(crate) fn detail_opacity(effective_scale: f32) -> f32 {
    ((effective_scale - DETAIL_FROM) / (DETAIL_FULL - DETAIL_FROM)).clamp(0.0, 1.0)
}

/// The tile rectangle of a grid cell, moved by an ongoing drag.
pub(crate) fn tile_rect(cell: (usize, usize), drag: Point2) -> Rect {
    Rect::new(
        cell.0 as f32 * (TILE_WIDTH + TILE_GAP_X) + drag[0],
        cell.1 as f32 * (TILE_HEIGHT + TILE_GAP_Y) + drag[1],
        TILE_WIDTH,
        TILE_HEIGHT,
    )
}

/// The same cell with other gaps: the map of `Pulsations` keeps the places and shows them
/// closer.
pub(crate) fn snug_tile(tile: Rect, gap: Point2) -> Rect {
    let (column, row) = nearest_cell(tile);
    Rect::new(
        column as f32 * (tile.w + gap[0]),
        row as f32 * (tile.h + gap[1]),
        tile.w,
        tile.h,
    )
}

/// The grid cell a dropped tile snaps to (`R3`).
pub(crate) fn nearest_cell(tile: Rect) -> (usize, usize) {
    let cell = |value: f32, step: f32| (value / step).round().max(0.0) as usize;
    (
        cell(tile.x, TILE_WIDTH + TILE_GAP_X).min(GRID_COLUMNS - 1),
        cell(tile.y, TILE_HEIGHT + TILE_GAP_Y),
    )
}

/// Height the legend and the zoom box take at the bottom of the canvas.
fn bottom_bars(viewport: Point2) -> f32 {
    if viewport[0] < LEGEND_ONE_LINE {
        OVERVIEW_BOTTOM + LEGEND_LINE
    } else {
        OVERVIEW_BOTTOM
    }
}

/// The camera that shows every tile between the floating bars.
pub(crate) fn overview_camera(tiles: &[Rect], viewport: Point2) -> Camera {
    let Some(all) = Rect::bounding(tiles.iter().copied()) else {
        return Camera::default();
    };
    let width = (viewport[0] - 2.0 * OVERVIEW_SIDE).max(120.0);
    let height = (viewport[1] - OVERVIEW_TOP - bottom_bars(viewport)).max(120.0);
    let k = (width / all.w).min(height / all.h).clamp(MIN_ZOOM, 1.0);
    Camera {
        k,
        x: (viewport[0] - all.w * k) * 0.5 - all.x * k,
        y: OVERVIEW_TOP + (height - all.h * k) * 0.5 - all.y * k,
    }
}

/// The camera that opens one tile: whole when it fits at a readable scale, otherwise around the
/// blocks that are working (`active`), otherwise from the start of the pipeline.
pub(crate) fn focus_camera(
    tile: Rect,
    content: Rect,
    inner: InnerTransform,
    active: &[Rect],
    viewport: Point2,
) -> Camera {
    let width = (viewport[0] - 72.0).max(160.0);
    let bottom = bottom_bars(viewport) + 12.0;
    let height = (viewport[1] - OVERVIEW_TOP - bottom).max(120.0);
    let fit = (width / content.w).min(height / content.h);
    let floor = (height / content.h).clamp(MIN_FOCUS_SCALE_TALL, MIN_FOCUS_SCALE);
    let scale = fit.clamp(floor, MAX_FOCUS_SCALE);
    let [mut cx, mut cy] = content.center();
    let half_w = width / (2.0 * scale);
    let half_h = height / (2.0 * scale);
    let around = Rect::bounding(active.iter().copied()).map(Rect::center);
    if content.w > 2.0 * half_w {
        let wanted = around.map_or(content.x + half_w, |center| center[0]);
        cx = wanted.clamp(content.x + half_w, content.right() - half_w);
    }
    if content.h > 2.0 * half_h {
        let wanted = around.map_or(content.y + half_h, |center| center[1]);
        cy = wanted.clamp(content.y + half_h, content.bottom() - half_h);
    }
    let [x, y] = inner.point([cx, cy]);
    Camera::centred_on(
        [tile.x + x, tile.y + y],
        scale / inner.s,
        viewport,
        OVERVIEW_TOP - bottom,
    )
}

/// A camera flight (`N175`): the centre travels straight while the zoom interpolates in log space
/// and dips on the way, so a long trip shows where it is going. Reduced motion lands at once and
/// fades in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CameraFlight {
    from: Camera,
    to: Camera,
    viewport: Point2,
    duration: Duration,
    started_at: Instant,
    dip: f32,
    fade: bool,
}

impl CameraFlight {
    pub(crate) const ZOOM_IN: Duration = Duration::from_millis(620);
    pub(crate) const ZOOM_OUT: Duration = Duration::from_millis(560);
    pub(crate) const FIT: Duration = Duration::from_millis(380);

    pub(crate) fn new(
        from: Camera,
        to: Camera,
        viewport: Point2,
        duration: Duration,
        now: Instant,
    ) -> Self {
        let fade = motion::reduced_motion();
        let centre = [viewport[0] * 0.5, viewport[1] * 0.5];
        let (a, b) = (from.world(centre), to.world(centre));
        let distance = (b[0] - a[0]).hypot(b[1] - a[1]) * from.k.min(to.k);
        Self {
            from,
            to,
            viewport,
            duration: if fade { motion::REDUCED_FADE } else { duration },
            started_at: now,
            dip: (distance / viewport[0].max(viewport[1]).max(1.0) * 0.7).min(0.7),
            fade,
        }
    }

    /// `(camera, opacity, done)` at `now`.
    pub(crate) fn sample(&self, now: Instant) -> (Camera, f32, bool) {
        let elapsed = now.saturating_duration_since(self.started_at).as_secs_f32();
        let u = (elapsed / self.duration.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
        if u >= 1.0 {
            return (self.to, 1.0, true);
        }
        if self.fade {
            return (self.to, u, false);
        }
        let e = motion::ease_in_out_cubic(u);
        let centre = [self.viewport[0] * 0.5, self.viewport[1] * 0.5];
        let (a, b) = (self.from.world(centre), self.to.world(centre));
        let k = (self.from.k.ln() + (self.to.k.ln() - self.from.k.ln()) * e
            - self.dip * (std::f32::consts::PI * u).sin())
        .exp();
        let world = [a[0] + (b[0] - a[0]) * e, a[1] + (b[1] - a[1]) * e];
        (Camera::centred_on(world, k, self.viewport, 0.0), 1.0, false)
    }
}

// ------------------------------------------------------------------ curves

/// A cubic Bézier: start, two controls, end.
pub(crate) type Curve = [Point2; 4];

pub(crate) fn curve_point(curve: &Curve, t: f32) -> Point2 {
    let u = 1.0 - t;
    let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    let mut point = [0.0, 0.0];
    for (weight, control) in weights.into_iter().zip(curve) {
        point[0] += weight * control[0];
        point[1] += weight * control[1];
    }
    point
}

/// Unit direction of travel at `t`.
pub(crate) fn curve_direction(curve: &Curve, t: f32) -> Point2 {
    let a = curve_point(curve, (t - 0.02).max(0.0));
    let b = curve_point(curve, (t + 0.02).min(1.0));
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx.hypot(dy).max(0.001);
    [dx / length, dy / length]
}

fn straight(a: Point2, b: Point2) -> Curve {
    let third = |t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    [a, third(1.0 / 3.0), third(2.0 / 3.0), b]
}

pub(crate) fn map_curve(curve: Curve, map: impl Fn(Point2) -> Point2) -> Curve {
    curve.map(map)
}

// ------------------------------------------------------------------ pipeline graph

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeShape {
    Agent,
    /// An agent followed by a human checkpoint.
    Checkpoint,
    /// A node the app itself runs, such as a commit.
    Action,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GraphNode {
    pub(crate) id: String,
    pub(crate) rect: Rect,
    pub(crate) shape: NodeShape,
    /// Retries itself and no reviewer returns work to it: the thumbnail shows the handle.
    pub(crate) self_loop: bool,
    pub(crate) branch_only: bool,
    pub(crate) cross_project: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EdgeKind {
    Artifact,
    /// One agent may ask the other while it works.
    Consultation,
    /// A reviewer sends the failing part back to its author.
    Return,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GraphEdge {
    pub(crate) from: usize,
    pub(crate) to: usize,
    pub(crate) kind: EdgeKind,
    pub(crate) label: Option<String>,
    pub(crate) cross_project: bool,
    /// The edge between the blocks, in content units.
    pub(crate) curve: Curve,
    /// Centre of the label, away from every block when there is room.
    pub(crate) label_at: Point2,
}

/// The blocks and links of one pipeline, placed.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct PipelineGraph {
    pub(crate) nodes: Vec<GraphNode>,
    pub(crate) edges: Vec<GraphEdge>,
}

pub(crate) const EDGE_LABEL_HEIGHT: f32 = 18.0;

pub(crate) fn edge_label_width(label: &str) -> f32 {
    label.chars().count() as f32 * 6.6 + 12.0
}

impl PipelineGraph {
    pub(crate) fn new(
        pipeline_id: &str,
        file: &PipelineFileV1,
        layout: &PipelinesLocalLayout,
        runtime: &HashMap<String, NodeRuntimeView>,
    ) -> Self {
        let automatic = automatic_positions(file);
        let position = |id: &str| {
            layout
                .saved_node_pos(pipeline_id, id)
                .or_else(|| automatic.get(id).copied())
                .unwrap_or([40.0, 190.0])
        };
        let returned: HashSet<&str> = file
            .links
            .iter()
            .filter(|link| link.kind == LinkKind::ReviewerReturnsToAuthor)
            .map(|link| link.to.as_str())
            .collect();
        let mut nodes = Vec::with_capacity(file.agents.len() + file.actions.len());
        for agent in &file.agents {
            let id = agent.id.as_str();
            let [x, y] = position(id);
            let seen = runtime.get(id);
            nodes.push(GraphNode {
                id: id.to_owned(),
                rect: Rect::new(x, y, AGENT_WIDTH, AGENT_HEIGHT),
                shape: if agent.checkpoint.is_some() {
                    NodeShape::Checkpoint
                } else {
                    NodeShape::Agent
                },
                self_loop: agent.loop_config.as_ref().is_some_and(|l| l.enabled)
                    && !returned.contains(id),
                branch_only: seen.is_some_and(|r| r.branch_exclusive),
                cross_project: seen.is_some_and(|r| r.cross_project_source.is_some()),
            });
        }
        for action in &file.actions {
            let id = action.id.as_str();
            let [x, y] = position(id);
            nodes.push(GraphNode {
                id: id.to_owned(),
                rect: Rect::new(x, y, ACTION_WIDTH, ACTION_HEIGHT),
                shape: NodeShape::Action,
                self_loop: false,
                branch_only: false,
                cross_project: false,
            });
        }
        let index: HashMap<String, usize> = nodes
            .iter()
            .enumerate()
            .map(|(i, node)| (node.id.clone(), i))
            .collect();
        let find = |id: &str| index.get(id).copied();

        // What came from another project keeps its colour all the way down (`N75`).
        let mut reached: VecDeque<usize> = (0..nodes.len())
            .filter(|i| nodes[*i].cross_project)
            .collect();
        while let Some(from) = reached.pop_front() {
            for link in file.links.iter().filter(|l| l.kind == LinkKind::Forward) {
                if find(link.from.as_str()) == Some(from)
                    && let Some(to) = find(link.to.as_str())
                    && !nodes[to].cross_project
                {
                    nodes[to].cross_project = true;
                    reached.push_back(to);
                }
            }
        }

        let mut drafts: Vec<(usize, usize, EdgeKind, Option<String>)> = Vec::new();
        for link in &file.links {
            if let (Some(from), Some(to)) = (find(link.from.as_str()), find(link.to.as_str())) {
                let kind = match link.kind {
                    LinkKind::Forward => EdgeKind::Artifact,
                    LinkKind::ReviewerReturnsToAuthor => EdgeKind::Return,
                };
                drafts.push((from, to, kind, link.artifact.clone()));
            }
        }
        for agent in &file.agents {
            for target in &agent.permissions.consult_agents {
                if let (Some(from), Some(to)) = (find(agent.id.as_str()), find(target.as_str())) {
                    drafts.push((from, to, EdgeKind::Consultation, Some("question".into())));
                }
            }
        }

        let has_returns = drafts.iter().any(|d| d.2 == EdgeKind::Return);
        let blocks: Vec<Rect> = nodes.iter().map(|node| node.rect).collect();
        let mut labels: Vec<Rect> = Vec::new();
        let mut edges = Vec::with_capacity(drafts.len());
        for (from, to, kind, label) in &drafts {
            let (from, to, kind) = (*from, *to, *kind);
            let reversed = kind == EdgeKind::Artifact
                && drafts
                    .iter()
                    .any(|d| d.0 == to && d.1 == from && d.2 == EdgeKind::Artifact);
            let offset = match (reversed, from < to) {
                (false, _) => 0.0,
                (true, true) => -16.0,
                (true, false) => 16.0,
            };
            let curve = block_curve(blocks[from], blocks[to], kind, offset, has_returns);
            let label_at = match label {
                Some(text) => {
                    let at = place_label(&curve, edge_label_width(text), &blocks, &labels);
                    labels.push(label_rect(at, edge_label_width(text)));
                    at
                }
                None => curve_point(&curve, 0.5),
            };
            edges.push(GraphEdge {
                from,
                to,
                kind,
                label: label.clone(),
                cross_project: kind == EdgeKind::Artifact
                    && nodes[from].cross_project
                    && nodes[to].cross_project,
                curve,
                label_at,
            });
        }
        Self { nodes, edges }
    }

    /// The space the blocks take, or a small default for an empty pipeline.
    pub(crate) fn bounds(&self) -> Rect {
        Rect::bounding(self.nodes.iter().map(|node| node.rect))
            .unwrap_or(Rect::new(0.0, 0.0, 640.0, 300.0))
    }
}

/// Columns by distance from the entry, blocks of a column stacked around one middle line: what a
/// pipeline looks like until the developer arranges it (`N160`).
pub(crate) fn automatic_positions(file: &PipelineFileV1) -> HashMap<String, Point2> {
    let ids: Vec<&str> = file
        .agents
        .iter()
        .map(|agent| agent.id.as_str())
        .chain(file.actions.iter().map(|action| action.id.as_str()))
        .collect();
    let forward: Vec<(&str, &str)> = file
        .links
        .iter()
        .filter(|link| link.kind == LinkKind::Forward)
        .map(|link| (link.from.as_str(), link.to.as_str()))
        .collect();
    let mut column: HashMap<&str, usize> = ids.iter().map(|id| (*id, 0)).collect();
    // Longest path; a cycle the validator will refuse stops moving after `ids.len()` passes.
    for _ in 0..ids.len() {
        let mut moved = false;
        for (from, to) in &forward {
            let (Some(a), Some(b)) = (column.get(from).copied(), column.get(to).copied()) else {
                continue;
            };
            if b <= a && a + 1 < ids.len() {
                column.insert(to, a + 1);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    // An agent that is only consulted sits under the one that asks.
    let linked: HashSet<&str> = forward.iter().flat_map(|(a, b)| [*a, *b]).collect();
    let mut consulted: HashMap<&str, &str> = HashMap::new();
    for agent in &file.agents {
        for target in &agent.permissions.consult_agents {
            if !linked.contains(target.as_str()) {
                consulted
                    .entry(target.as_str())
                    .or_insert(agent.id.as_str());
            }
        }
    }

    let columns = column.values().copied().max().unwrap_or(0) + 1;
    let mut x = 40.0;
    let mut positions = HashMap::new();
    for c in 0..columns {
        let members: Vec<&str> = ids
            .iter()
            .copied()
            .filter(|id| column[id] == c && !consulted.contains_key(id))
            .collect();
        if members.is_empty() {
            continue;
        }
        let step = if members.len() == 2 { 236.0 } else { 168.0 };
        let top = 190.0 - (members.len() - 1) as f32 * step * 0.5;
        for (row, id) in members.iter().enumerate() {
            positions.insert((*id).to_owned(), [x, top + row as f32 * step]);
        }
        // The gap after a column fits the longest label that crosses it.
        let widest = file
            .links
            .iter()
            .filter(|link| {
                link.kind == LinkKind::Forward && column.get(link.from.as_str()) == Some(&c)
            })
            .filter_map(|link| link.artifact.as_deref())
            .map(edge_label_width)
            .fold(0.0, f32::max);
        x += AGENT_WIDTH + (widest + 28.0).clamp(64.0, 168.0);
    }
    for (target, asker) in consulted {
        let [ax, ay] = positions.get(asker).copied().unwrap_or([40.0, 190.0]);
        let taken = positions
            .values()
            .filter(|p| (p[0] - ax).abs() < 1.0 && p[1] > ay)
            .count();
        positions.insert(target.to_owned(), [ax, ay + 208.0 + taken as f32 * 168.0]);
    }
    positions
}

/// The curve of a link between two blocks: side to side, or top to bottom when one is under the
/// other. Consultations and returns arch around the row of blocks instead of crossing it.
fn block_curve(a: Rect, b: Rect, kind: EdgeKind, offset: f32, has_returns: bool) -> Curve {
    let (ca, cb) = (a.center(), b.center());
    let (dx, dy) = (cb[0] - ca[0], cb[1] - ca[1]);
    let stacked = dy.abs() > dx.abs() * 0.9;
    match kind {
        EdgeKind::Return => {
            let depth = 84.0 + dx.abs() * 0.09;
            let (p, q) = ([ca[0], a.bottom()], [cb[0], b.bottom()]);
            let floor = p[1].max(q[1]) + depth;
            return [p, [p[0], floor], [q[0], floor], q];
        }
        EdgeKind::Consultation if !stacked => {
            let depth = 70.0 + dx.abs() * 0.08;
            return if has_returns {
                let (p, q) = ([ca[0], a.y], [cb[0], b.y]);
                let roof = p[1].min(q[1]) - depth;
                [p, [p[0], roof], [q[0], roof], q]
            } else {
                let (p, q) = ([ca[0], a.bottom()], [cb[0], b.bottom()]);
                let floor = p[1].max(q[1]) + depth;
                [p, [p[0], floor], [q[0], floor], q]
            };
        }
        EdgeKind::Consultation | EdgeKind::Artifact => {}
    }
    if stacked {
        let down = dy > 0.0;
        let p = [ca[0] + offset, if down { a.bottom() } else { a.y }];
        let q = [cb[0] + offset, if down { b.y } else { b.bottom() }];
        let bend = ((q[1] - p[1]).abs() * 0.5).max(24.0) * if down { 1.0 } else { -1.0 };
        return [p, [p[0], p[1] + bend], [q[0], q[1] - bend], q];
    }
    let right = dx >= 0.0;
    let p = [if right { a.right() } else { a.x }, ca[1] + offset];
    let q = [if right { b.x } else { b.right() }, cb[1] + offset];
    let bend = ((q[0] - p[0]).abs() * 0.5).max(24.0) * if right { 1.0 } else { -1.0 };
    [p, [p[0] + bend, p[1]], [q[0] - bend, q[1]], q]
}

fn label_rect(at: Point2, width: f32) -> Rect {
    Rect::new(
        at[0] - width * 0.5,
        at[1] - EDGE_LABEL_HEIGHT * 0.5,
        width,
        EDGE_LABEL_HEIGHT,
    )
}

/// A place for the label on its line that covers neither a block nor another label. The middle
/// is preferred; when no place is free, the label leaves the line, never the block.
fn place_label(curve: &Curve, width: f32, blocks: &[Rect], labels: &[Rect]) -> Point2 {
    let free = |at: Point2| {
        let rect = label_rect(at, width);
        !blocks.iter().any(|block| block.intersects(rect))
            && !labels
                .iter()
                .any(|label| label.inflated(2.0).intersects(rect))
    };
    for t in [
        0.5, 0.45, 0.55, 0.4, 0.6, 0.35, 0.65, 0.3, 0.7, 0.25, 0.75, 0.2, 0.8,
    ] {
        let at = curve_point(curve, t);
        if free(at) {
            return at;
        }
    }
    let middle = curve_point(curve, 0.5);
    (1..=8)
        .flat_map(|step| {
            [
                [middle[0], middle[1] - 14.0 * step as f32],
                [middle[0], middle[1] + 14.0 * step as f32],
            ]
        })
        .find(|at| free(*at))
        .unwrap_or(middle)
}

// ------------------------------------------------------------------ thumbnails

/// One link of the icon thumbnail, in tile units, with the arrow head of long links (`N303`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ThumbEdge {
    pub(crate) curve: Curve,
    pub(crate) kind: EdgeKind,
    pub(crate) cross_project: bool,
    pub(crate) arrow: bool,
}

/// The icon thumbnail of a pipeline, in tile units (`N303`): blocks become icons where they are.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Thumbnail {
    pub(crate) centers: Vec<Point2>,
    pub(crate) radius: f32,
    pub(crate) edges: Vec<ThumbEdge>,
}

impl Thumbnail {
    pub(crate) fn new(graph: &PipelineGraph, inner: InnerTransform) -> Self {
        let centers: Vec<Point2> = graph
            .nodes
            .iter()
            .map(|node| inner.point(node.rect.center()))
            .collect();
        let mut nearest = f32::INFINITY;
        for (i, a) in centers.iter().enumerate() {
            for b in &centers[i + 1..] {
                nearest = nearest.min((a[0] - b[0]).hypot(a[1] - b[1]));
            }
        }
        let edges = graph
            .edges
            .iter()
            .map(|edge| {
                let (a, b) = (centers[edge.from], centers[edge.to]);
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let sag = 18.0 + dx.abs() * 0.14;
                let (curve, straight_through) = match edge.kind {
                    EdgeKind::Consultation => {
                        ([a, [a[0], a[1] - sag], [b[0], b[1] - sag], b], false)
                    }
                    EdgeKind::Return if dx.abs() >= dy.abs() => {
                        ([a, [a[0], a[1] + sag], [b[0], b[1] + sag], b], false)
                    }
                    EdgeKind::Return => {
                        let side = 20.0 + dy.abs() * 0.12;
                        ([a, [a[0] + side, a[1]], [b[0] + side, b[1]], b], false)
                    }
                    EdgeKind::Artifact if dy.abs() < 1.0 || dx.abs() < 1.0 => {
                        (straight(a, b), true)
                    }
                    EdgeKind::Artifact => {
                        let middle = (a[0] + b[0]) * 0.5;
                        ([a, [middle, a[1]], [middle, b[1]], b], true)
                    }
                };
                ThumbEdge {
                    curve,
                    kind: edge.kind,
                    cross_project: edge.cross_project,
                    arrow: straight_through && dx.hypot(dy) > 60.0,
                }
            })
            .collect();
        Self {
            radius: if nearest.is_finite() {
                (nearest * 0.36).clamp(8.0, 14.0)
            } else {
                14.0
            },
            centers,
            edges,
        }
    }
}

// ------------------------------------------------------------------ links between pipelines

/// An arrow between two tiles (`N172`), in canvas pixels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TileArrow {
    /// Index into the arrows it was built from.
    pub(crate) index: usize,
    pub(crate) curve: Curve,
}

/// How close the pointer has to come to a line to be on it.
const LINE_REACH: f32 = 9.0;

/// The arrow under the pointer, the nearest when two are close.
pub(crate) fn arrow_at(arrows: &[TileArrow], point: Point2) -> Option<usize> {
    let distance = |curve: &Curve| {
        const STEPS: usize = 24;
        (0..STEPS)
            .map(|step| {
                let a = curve_point(curve, step as f32 / STEPS as f32);
                let b = curve_point(curve, (step + 1) as f32 / STEPS as f32);
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let length = (dx * dx + dy * dy).max(f32::EPSILON);
                let along = ((point[0] - a[0]) * dx + (point[1] - a[1]) * dy) / length;
                let along = along.clamp(0.0, 1.0);
                (a[0] + dx * along - point[0]).hypot(a[1] + dy * along - point[1])
            })
            .fold(f32::INFINITY, f32::min)
    };
    arrows
        .iter()
        .map(|arrow| (arrow.index, distance(&arrow.curve)))
        .filter(|(_, away)| *away <= LINE_REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// The camera that shows a whole pipeline, however small its blocks get.
pub(crate) fn whole_camera(
    tile: Rect,
    content: Rect,
    inner: InnerTransform,
    viewport: Point2,
) -> Camera {
    let bottom = bottom_bars(viewport) + 12.0;
    let width = (viewport[0] - 72.0).max(160.0);
    let height = (viewport[1] - OVERVIEW_TOP - bottom).max(120.0);
    let scale = (width / content.w)
        .min(height / content.h)
        .min(MAX_FOCUS_SCALE);
    let [x, y] = inner.point(content.center());
    Camera::centred_on(
        [tile.x + x, tile.y + y],
        scale / inner.s,
        viewport,
        OVERVIEW_TOP - bottom,
    )
}

/// How far away a pipeline on its own may be seen: whole, with as much room again around it.
/// `area` is its content in the world.
pub(crate) fn farthest_zoom(area: Rect, viewport: Point2) -> f32 {
    ((viewport[0] / area.w).min(viewport[1] / area.h) * 0.5).max(MIN_ZOOM)
}

/// Keeps what the camera looks at on the screen: the canvas goes on without end, and three
/// quarters of what could be seen of `area`, each way, never leave it nor hide under the bars.
pub(crate) fn keep_in_view(camera: Camera, area: Rect, viewport: Point2) -> Camera {
    let on_screen = camera.rect(area);
    let hold = |at: f32, length: f32, start: f32, room: f32| {
        let reach = length.max(room) * 0.5 - length.min(room) * 0.25;
        let middle = start + room * 0.5;
        let centre = at + length * 0.5;
        centre.clamp(middle - reach, middle + reach) - centre
    };
    let height = (viewport[1] - OVERVIEW_TOP - bottom_bars(viewport)).max(120.0);
    Camera {
        x: camera.x + hold(on_screen.x, on_screen.w, 0.0, viewport[0]),
        y: camera.y + hold(on_screen.y, on_screen.h, OVERVIEW_TOP, height),
        ..camera
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    fn facing(a: Rect, b: Rect) -> (Side, Side) {
        let (ca, cb) = (a.center(), b.center());
        let (dx, dy) = (cb[0] - ca[0], cb[1] - ca[1]);
        if dx.abs() >= dy.abs() * 0.6 {
            if dx >= 0.0 {
                (Side::Right, Side::Left)
            } else {
                (Side::Left, Side::Right)
            }
        } else if dy >= 0.0 {
            (Side::Bottom, Side::Top)
        } else {
            (Side::Top, Side::Bottom)
        }
    }

    fn normal(self) -> Point2 {
        match self {
            Side::Left => [-1.0, 0.0],
            Side::Right => [1.0, 0.0],
            Side::Top => [0.0, -1.0],
            Side::Bottom => [0.0, 1.0],
        }
    }

    /// Position `place` of `count` on this side.
    fn anchor(self, tile: Rect, place: usize, count: usize) -> Point2 {
        let share = (place + 1) as f32 / (count + 1) as f32;
        let level = tile.y + tile.h * share;
        match self {
            Side::Left => [tile.x - 2.0, level],
            Side::Right => [tile.right() + 2.0, level],
            Side::Top => [tile.x + tile.w * share, tile.y - 2.0],
            Side::Bottom => [tile.x + tile.w * share, tile.bottom() + 2.0],
        }
    }
}

/// Every arrow between visible tiles. Arrows that share a side spread along it in the order of
/// the tiles they go to.
pub(crate) fn tile_arrows(
    arrows: &[InterPipelineArrow],
    tiles: &HashMap<String, Rect>,
) -> Vec<TileArrow> {
    struct End<'a> {
        arrow: usize,
        start: bool,
        tile: &'a str,
        side: Side,
        towards: Point2,
    }
    let mut ends: Vec<End<'_>> = Vec::new();
    for (arrow, link) in arrows.iter().enumerate() {
        let (Some(a), Some(b)) = (
            tiles.get(&link.from_pipeline_id),
            tiles.get(&link.to_pipeline_id),
        ) else {
            continue;
        };
        if link.from_pipeline_id == link.to_pipeline_id {
            continue;
        }
        let (from, to) = Side::facing(*a, *b);
        ends.push(End {
            arrow,
            start: true,
            tile: &link.from_pipeline_id,
            side: from,
            towards: b.center(),
        });
        ends.push(End {
            arrow,
            start: false,
            tile: &link.to_pipeline_id,
            side: to,
            towards: a.center(),
        });
    }
    let mut anchors: HashMap<(usize, bool), (Point2, Side)> = HashMap::new();
    for end in &ends {
        let key = |other: &End<'_>| match end.side {
            Side::Left | Side::Right => other.towards[1],
            Side::Top | Side::Bottom => other.towards[0],
        };
        let mut shared: Vec<&End<'_>> = ends
            .iter()
            .filter(|other| other.tile == end.tile && other.side == end.side)
            .collect();
        shared.sort_by(|a, b| key(a).total_cmp(&key(b)).then(a.arrow.cmp(&b.arrow)));
        let place = shared
            .iter()
            .position(|other| other.arrow == end.arrow && other.start == end.start)
            .unwrap_or(0);
        anchors.insert(
            (end.arrow, end.start),
            (
                end.side.anchor(tiles[end.tile], place, shared.len()),
                end.side,
            ),
        );
    }
    let mut placed = Vec::new();
    for index in 0..arrows.len() {
        let (Some((p, from)), Some((q, to))) =
            (anchors.get(&(index, true)), anchors.get(&(index, false)))
        else {
            continue;
        };
        let bend = ((q[0] - p[0]).hypot(q[1] - p[1]) / 2.2).max(24.0);
        let (n, m) = (from.normal(), to.normal());
        let curve = [
            *p,
            [p[0] + n[0] * bend, p[1] + n[1] * bend],
            [q[0] + m[0] * bend, q[1] + m[1] * bend],
            *q,
        ];
        placed.push(TileArrow { index, curve });
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipelines_v4::actions::{mk_agent, mk_link};
    use crate::pipelines_v4::build_simple_pipeline_file;
    use ikore_contracts::pipeline_file::{AgentBlockV1, AgentLinkV1};

    const VIEWPORT: Point2 = [760.0, 540.0];

    fn agent(id: &str) -> AgentBlockV1 {
        mk_agent(id, id, "codex", "gpt-5.4", "Do it.", &[], false, None, &[])
    }

    fn graph(agents: Vec<AgentBlockV1>, links: Vec<AgentLinkV1>) -> PipelineGraph {
        let file = build_simple_pipeline_file("Demo", agents, links, vec![], vec![], vec![]);
        PipelineGraph::new(
            "demo",
            &file,
            &PipelinesLocalLayout::default(),
            &HashMap::new(),
        )
    }

    fn fan_out() -> PipelineGraph {
        graph(
            ["plan", "code", "tests", "docs", "review"]
                .map(agent)
                .to_vec(),
            vec![
                mk_link("plan", "code", LinkKind::Forward, Some("approved_plan")),
                mk_link("code", "tests", LinkKind::Forward, Some("patch_notes.md")),
                mk_link("code", "docs", LinkKind::Forward, Some("patch_notes.md")),
                mk_link("tests", "review", LinkKind::Forward, Some("test_report")),
                mk_link("docs", "review", LinkKind::Forward, Some("docs_diff")),
                mk_link(
                    "review",
                    "code",
                    LinkKind::ReviewerReturnsToAuthor,
                    Some("failing_excerpt"),
                ),
            ],
        )
    }

    #[test]
    fn the_first_arrangement_reads_left_to_right_without_overlaps() {
        let graph = fan_out();
        let x = |id: &str| {
            graph
                .nodes
                .iter()
                .find(|node| node.id == id)
                .expect("the block exists")
                .rect
                .x
        };
        assert!(x("plan") < x("code") && x("code") < x("tests"));
        assert_eq!(x("tests"), x("docs"));
        assert!(x("docs") < x("review"));
        for (i, a) in graph.nodes.iter().enumerate() {
            for b in &graph.nodes[i + 1..] {
                assert!(!a.rect.intersects(b.rect), "{} over {}", a.id, b.id);
            }
        }
    }

    #[test]
    fn a_link_label_never_covers_a_block_or_another_label() {
        let graph = fan_out();
        let labels: Vec<Rect> = graph
            .edges
            .iter()
            .filter_map(|edge| {
                edge.label
                    .as_deref()
                    .map(|text| label_rect(edge.label_at, edge_label_width(text)))
            })
            .collect();
        assert_eq!(labels.len(), 6);
        for (i, label) in labels.iter().enumerate() {
            for node in &graph.nodes {
                assert!(!label.intersects(node.rect), "label {i} over {}", node.id);
            }
            for other in &labels[i + 1..] {
                assert!(!label.intersects(*other), "label {i} over another");
            }
        }
    }

    #[test]
    fn the_overview_shows_every_tile_and_a_focus_reads_the_active_blocks() {
        let tiles: Vec<Rect> = [(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (2, 1), (0, 2)]
            .map(|cell| tile_rect(cell, [0.0, 0.0]))
            .to_vec();
        let overview = overview_camera(&tiles, VIEWPORT);
        let screen = Rect::new(0.0, 0.0, VIEWPORT[0], VIEWPORT[1]);
        for tile in &tiles {
            let rect = overview.rect(*tile);
            assert!(rect.x >= 0.0 && rect.right() <= screen.w, "{rect:?}");
            assert!(rect.y >= 0.0 && rect.bottom() <= screen.h, "{rect:?}");
        }

        let graph = fan_out();
        let content = graph.bounds();
        let inner = InnerTransform::fit(content);
        let active = graph.nodes[2].rect;
        let camera = focus_camera(tiles[1], content, inner, &[active], VIEWPORT);
        let projection = Projection::new(camera, tiles[1], inner);
        assert!((MIN_FOCUS_SCALE - 0.001..=MAX_FOCUS_SCALE + 0.001).contains(&projection.scale));
        let shown = projection.rect(active);
        assert!(shown.x >= 0.0 && shown.right() <= VIEWPORT[0], "{shown:?}");
        assert!((detail_opacity(projection.scale) - 1.0).abs() < f32::EPSILON);
        assert_eq!(detail_opacity(overview.k * inner.s), 0.0);
    }

    #[test]
    fn a_flight_dips_on_the_way_and_lands_exactly() {
        let _guard = motion::MotionTestGuard::new();
        motion::set_qa_motion_override(Some(false));
        let now = Instant::now();
        let from = Camera {
            x: 0.0,
            y: 0.0,
            k: 1.0,
        };
        let to = Camera {
            x: -900.0,
            y: -200.0,
            k: 1.0,
        };
        let flight = CameraFlight::new(from, to, VIEWPORT, CameraFlight::ZOOM_IN, now);
        let (middle, _, done) = flight.sample(now + CameraFlight::ZOOM_IN / 2);
        assert!(!done && middle.k < 0.95, "{middle:?}");
        assert_eq!(
            flight.sample(now + CameraFlight::ZOOM_IN),
            (to, 1.0, true),
            "the flight ends exactly on its target"
        );

        motion::set_qa_motion_override(Some(true));
        let still = CameraFlight::new(from, to, VIEWPORT, CameraFlight::ZOOM_IN, now);
        assert_eq!(still.sample(now).0, to, "reduced motion never travels");
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let camera = Camera {
            x: 30.0,
            y: -80.0,
            k: 0.6,
        };
        let anchor = [310.0, 220.0];
        let before = camera.world(anchor);
        let after = camera.zoomed_at(1.3, anchor).world(anchor);
        assert!((before[0] - after[0]).abs() < 0.01 && (before[1] - after[1]).abs() < 0.01);
    }

    #[test]
    fn a_dropped_tile_snaps_to_the_nearest_cell() {
        assert_eq!(nearest_cell(tile_rect((1, 0), [280.0, 40.0])), (2, 0));
        assert_eq!(nearest_cell(tile_rect((2, 1), [900.0, 500.0])), (2, 2));
        assert_eq!(nearest_cell(tile_rect((0, 0), [-400.0, -90.0])), (0, 0));
    }

    #[test]
    fn arrows_that_share_a_side_spread_and_the_pointer_finds_the_one_it_is_on() {
        let tiles: HashMap<String, Rect> = [("a", (0, 0)), ("b", (1, 0)), ("c", (1, 1))]
            .into_iter()
            .map(|(id, cell)| (id.to_owned(), tile_rect(cell, [0.0, 0.0])))
            .collect();
        let link = |from: &str, to: &str| InterPipelineArrow {
            from_pipeline_id: from.into(),
            to_pipeline_id: to.into(),
            label: "feature created".into(),
            bidirectional: false,
        };
        let arrows = [link("a", "b"), link("b", "a"), link("a", "c")];
        let placed = tile_arrows(&arrows, &tiles);
        assert_eq!(placed.len(), 3);
        assert_ne!(placed[0].curve[0], placed[1].curve[3]);
        for arrow in &placed {
            let on_it = curve_point(&arrow.curve, 0.4);
            assert_eq!(arrow_at(&placed, on_it), Some(arrow.index));
        }
        assert_eq!(arrow_at(&placed, tiles["a"].center()), None);
    }

    #[test]
    fn a_pipeline_on_its_own_never_leaves_the_screen() {
        let area = Rect::new(400.0, 300.0, 320.0, 160.0);
        for (k, travel) in [(0.4, 5_000.0), (1.0, -9_000.0), (4.0, 20_000.0)] {
            let camera = Camera {
                k,
                x: travel,
                y: -travel,
            };
            let kept = keep_in_view(camera, area, VIEWPORT);
            assert_eq!(kept.k, k);
            let seen = kept.rect(area);
            let shown = |at: f32, length: f32, start: f32, room: f32| {
                let seen = (at + length).min(start + room) - at.max(start);
                assert!(seen >= length.min(room) * 0.75 - 0.1, "{seen} at {k}");
            };
            let height = VIEWPORT[1] - OVERVIEW_TOP - bottom_bars(VIEWPORT);
            shown(seen.x, seen.w, 0.0, VIEWPORT[0]);
            shown(seen.y, seen.h, OVERVIEW_TOP, height);
        }
        // From the farthest, the whole pipeline takes at most half of the screen.
        let far = farthest_zoom(area, VIEWPORT);
        assert!(area.w * far <= VIEWPORT[0] * 0.5 + 0.1);
        assert!(area.h * far <= VIEWPORT[1] * 0.5 + 0.1);
    }
}
