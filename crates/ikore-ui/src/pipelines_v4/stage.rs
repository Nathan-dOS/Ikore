//! The live side of the `Pipelines` world: where the camera is, what the pointer is moving and
//! the placed view of every tile. `world.rs` holds the geometry, `canvas_view.rs` the painting.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Bounds, Context, Pixels, Point, ScrollDelta, ScrollWheelEvent};
use ikore_contracts::pipeline_file::PipelineFileV1;
use ikore_core::companion_drawings::{CanvasSceneV1, geometry::scene_bounds};

use super::world::{
    Camera, CameraFlight, InnerTransform, PipelineGraph, Point2, Projection, Rect, Thumbnail,
    TileArrow, arrow_at, detail_opacity, farthest_zoom, focus_camera, keep_in_view, nearest_cell,
    overview_camera, tile_arrows, tile_rect, whole_camera,
};
use super::{
    GridTileKind, ParallelKind, PipelineTileEntry, PipelinesLocalLayout, PipelinesV4State,
    PipelinesZoom, TileUrgency, compute_parallel_kinds, detect_write_scope_overlaps,
};
use crate::app_model::AppModel;
use crate::motion;

/// A pointer has to travel this far before a press becomes a drag.
const DRAG_THRESHOLD: f32 = 4.0;
/// A soft pulse needs no more than this; the display rate stays for flights and drags.
const PULSE_TICK: Duration = Duration::from_millis(40);
/// The other pipelines leave and come back while the camera flies.
const COMPANY_FADE: Duration = Duration::from_millis(260);
/// The scales at which the blocks give way to the thumbnail and come back, apart enough for a
/// hand that rests between them.
const BLOCKS_LEAVE: f32 = 0.25;
const BLOCKS_RETURN: f32 = 0.28;
const BLOCKS_FADE: Duration = Duration::from_millis(140);

/// What the pointer is moving.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CanvasDrag {
    Pan {
        start: Point2,
        camera: Camera,
        moved: bool,
    },
    Tile {
        id: String,
        start: Point2,
        /// How far the tile is from its cell, in world units.
        offset: Point2,
        moved: bool,
    },
    Block {
        pipeline_id: String,
        block_id: String,
        start: Point2,
        origin: Point2,
        moved: bool,
    },
}

impl CanvasDrag {
    fn moved(&self) -> bool {
        match self {
            Self::Pan { moved, .. } | Self::Tile { moved, .. } | Self::Block { moved, .. } => {
                *moved
            }
        }
    }
}

/// Everything a tile needs to be painted, placed once and kept until the definition, the
/// arrangement or a mark changes.
#[derive(Debug)]
pub(crate) struct TileView {
    pub(crate) graph: PipelineGraph,
    pub(crate) content: Rect,
    pub(crate) inner: InnerTransform,
    pub(crate) thumbnail: Thumbnail,
    pub(crate) parallel: HashMap<String, ParallelKind>,
    /// Why each of these agents may not run next to another one.
    pub(crate) overlaps: HashMap<String, String>,
}

#[derive(PartialEq)]
struct TileKey {
    file: Option<PipelineFileV1>,
    positions: Option<BTreeMap<String, Point2>>,
    marks: BTreeMap<String, (bool, bool)>,
    drawing: Option<Arc<CanvasSceneV1>>,
}

/// A value that goes to another one in a moment.
#[derive(Debug, Clone, Copy)]
struct Fade {
    value: f32,
    run: Option<(f32, f32, Instant)>,
}

impl Fade {
    const fn at(value: f32) -> Self {
        Self { value, run: None }
    }

    fn goal(&self) -> f32 {
        self.run.map_or(self.value, |(_, to, _)| to)
    }

    /// True while there is more to go.
    fn toward(&mut self, goal: f32, length: Duration, now: Instant) -> bool {
        if self.goal() != goal {
            self.run = Some((self.value, goal, now));
        }
        let Some((from, to, since)) = self.run else {
            return false;
        };
        let part = now.saturating_duration_since(since).as_secs_f32() / length.as_secs_f32();
        if part >= 1.0 || motion::reduced_motion() {
            *self = Self::at(to);
            return false;
        }
        self.value = from + (to - from) * part;
        true
    }
}

/// The camera and pointer state of the canvas.
pub(crate) struct CanvasStage {
    pub(crate) camera: Camera,
    flight: Option<CameraFlight>,
    /// A flight asked for since the last frame; it starts once the canvas size is known.
    next_flight: Option<Duration>,
    /// The size the resting camera was placed for.
    placed_for: Option<Point2>,
    /// The developer moved the camera by hand, so a new size or tile does not take it back.
    moved_by_hand: bool,
    /// Bounds of the canvas area in the window, measured while painting.
    pub(crate) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) opacity: f32,
    pub(crate) drag: Option<CanvasDrag>,
    pub(crate) clock: Instant,
    pulse_scheduled: bool,
    /// The tile a flight goes to or comes from. The others keep their thumbnail in the air.
    subject: Option<String>,
    /// The link between pipelines the pointer is on: only then its name shows.
    pub(crate) hovered_link: Option<usize>,
    /// How much of the other pipelines shows. A pipeline in focus is alone on the canvas.
    company: Fade,
    /// How much of the blocks of the pipeline in focus shows; its thumbnail has the rest.
    blocks: Fade,
    /// The camera was asked for the whole pipeline, not for the blocks that work.
    whole: bool,
    views: RefCell<HashMap<String, (TileKey, Rc<TileView>)>>,
}

impl Default for CanvasStage {
    fn default() -> Self {
        Self {
            camera: Camera::default(),
            flight: None,
            next_flight: None,
            placed_for: None,
            moved_by_hand: false,
            bounds: Rc::default(),
            opacity: 1.0,
            drag: None,
            clock: Instant::now(),
            pulse_scheduled: false,
            subject: None,
            hovered_link: None,
            company: Fade::at(1.0),
            blocks: Fade::at(0.0),
            whole: false,
            views: RefCell::default(),
        }
    }
}

impl CanvasStage {
    pub(crate) fn size(&self) -> Point2 {
        let size = self.bounds.get().size;
        [f32::from(size.width), f32::from(size.height)]
    }

    fn local(&self, position: Point<Pixels>) -> Point2 {
        let origin = self.bounds.get().origin;
        [
            f32::from(position.x - origin.x),
            f32::from(position.y - origin.y),
        ]
    }

    pub(crate) fn company(&self) -> f32 {
        self.company.value
    }

    pub(crate) fn flying(&self) -> bool {
        self.flight.is_some() || self.next_flight.is_some()
    }

    /// Starts a flight to whatever the screen now focuses. A screen that was never painted has
    /// nowhere to fly from: the camera is placed there at once.
    pub(crate) fn fly(&mut self, duration: Duration) {
        self.next_flight = Some(duration);
        self.moved_by_hand = false;
        self.whole = false;
        self.drag = None;
    }

    /// Puts the camera back where a visit left it (`N163`), as if it was moved there by hand.
    pub(crate) fn put_back(&mut self, camera: Camera) {
        self.flight = None;
        self.next_flight = None;
        self.camera = camera;
        self.moved_by_hand = true;
        self.placed_for = Some(self.size());
    }

    /// Forgets the camera, so the next frame places it instead of flying (a project switch).
    pub(crate) fn reset(&mut self) {
        *self = Self {
            bounds: self.bounds.clone(),
            ..Self::default()
        };
    }

    fn view(&self, tile: &PipelineTileEntry, layout: &PipelinesLocalLayout) -> Rc<TileView> {
        let marks: BTreeMap<String, (bool, bool)> = tile
            .node_runtime
            .iter()
            .map(|(id, run)| {
                let marks = (run.branch_exclusive, run.cross_project_source.is_some());
                (id, marks)
            })
            .filter(|(_, marks)| *marks != (false, false))
            .map(|(id, marks)| (id.clone(), marks))
            .collect();
        // Compared in place: this runs for every tile on every frame.
        if let Some((known, view)) = self.views.borrow().get(&tile.id)
            && known.file == tile.file
            && known.positions.as_ref() == layout.node_positions.get(&tile.id)
            && known.marks == marks
            && known.drawing == tile.drawing
        {
            return view.clone();
        }
        let key = TileKey {
            file: tile.file.clone(),
            positions: layout.node_positions.get(&tile.id).cloned(),
            marks,
            drawing: tile.drawing.clone(),
        };
        let view = Rc::new(TileView::new(tile, layout));
        self.views
            .borrow_mut()
            .insert(tile.id.clone(), (key, view.clone()));
        view
    }
}

impl TileView {
    pub(super) fn new(tile: &PipelineTileEntry, layout: &PipelinesLocalLayout) -> Self {
        let graph = tile
            .file
            .as_ref()
            .map(|file| PipelineGraph::new(&tile.id, file, layout, &tile.node_runtime))
            .unwrap_or_default();
        let content = match &tile.drawing {
            Some(scene) if !scene.elements.is_empty() => {
                let bounds = scene_bounds(scene);
                Rect::new(
                    bounds.x,
                    bounds.y,
                    bounds.width.max(1.0),
                    bounds.height.max(1.0),
                )
            }
            _ => graph.bounds(),
        };
        let inner = InnerTransform::fit(content);
        let mut overlaps = HashMap::new();
        if let Some(file) = &tile.file {
            for overlap in detect_write_scope_overlaps(file) {
                for id in [overlap.left_agent_id, overlap.right_agent_id] {
                    if !id.is_empty() {
                        overlaps.insert(id, overlap.reason.clone());
                    }
                }
            }
        }
        Self {
            thumbnail: Thumbnail::new(&graph, inner),
            parallel: tile
                .file
                .as_ref()
                .map(compute_parallel_kinds)
                .unwrap_or_default(),
            graph,
            content,
            inner,
            overlaps,
        }
    }
}

/// A tile where it is on screen this frame.
pub(crate) struct PlacedTile {
    pub(crate) index: usize,
    pub(crate) id: String,
    pub(crate) rect: Rect,
    pub(crate) projection: Projection,
    /// How much of the blocks shows; the thumbnail has the rest.
    pub(crate) detail: f32,
    /// How much of the tile shows at all.
    pub(crate) presence: f32,
    pub(crate) view: Rc<TileView>,
}

impl PipelinesV4State {
    /// The world rectangle of every tile, by id.
    pub(crate) fn tile_rects(&self) -> HashMap<String, Rect> {
        self.tiles
            .iter()
            .enumerate()
            .map(|(index, tile)| (tile.id.clone(), self.tile_rect(index, &tile.id)))
            .collect()
    }

    fn tile_rect(&self, index: usize, id: &str) -> Rect {
        let offset = match &self.stage.drag {
            Some(CanvasDrag::Tile {
                id: dragged,
                offset,
                moved: true,
                ..
            }) if dragged == id => *offset,
            _ => [0.0, 0.0],
        };
        let cell = self.layout.cell_of(id, index, super::world::GRID_COLUMNS);
        tile_rect(cell, offset)
    }

    pub(crate) fn tile_view(&self, tile: &PipelineTileEntry) -> Rc<TileView> {
        self.stage.view(tile, &self.layout)
    }

    /// Every tile that touches the canvas area, placed at the current camera.
    pub(crate) fn placed_tiles(&self) -> Vec<PlacedTile> {
        let [width, height] = self.stage.size();
        let screen = Rect::new(0.0, 0.0, width, height);
        let own = self.selected_pipeline_id().or_else(|| {
            let returning = self.zoom == PipelinesZoom::Overview;
            self.stage.subject.as_deref().filter(|_| returning)
        });
        self.tiles
            .iter()
            .enumerate()
            .filter_map(|(index, tile)| {
                let presence = if own == Some(tile.id.as_str()) {
                    1.0
                } else {
                    self.stage.company.value
                };
                if presence <= 0.01 {
                    return None;
                }
                let world = self.tile_rect(index, &tile.id);
                let rect = self.stage.camera.rect(world);
                rect.intersects(screen).then(|| {
                    let view = self.tile_view(tile);
                    let projection = Projection::new(self.stage.camera, world, view.inner);
                    let subject = self.stage.subject.as_ref() == Some(&tile.id);
                    let detail = match &self.zoom {
                        _ if self.stage.flying() && subject => detail_opacity(projection.scale),
                        PipelinesZoom::InsidePipeline { pipeline_id, .. }
                            if *pipeline_id == tile.id =>
                        {
                            self.stage.blocks.value
                        }
                        PipelinesZoom::InsideDrawing { drawing_id } if *drawing_id == tile.id => {
                            1.0
                        }
                        _ => 0.0,
                    };
                    PlacedTile {
                        index,
                        id: tile.id.clone(),
                        rect,
                        projection,
                        detail,
                        presence,
                        view,
                    }
                })
            })
            .collect()
    }

    /// The links between the pipelines, where the camera puts them.
    pub(crate) fn arrows_on_screen(&self) -> Vec<TileArrow> {
        let camera = self.stage.camera;
        let tiles: HashMap<String, Rect> = self
            .tile_rects()
            .into_iter()
            .map(|(id, rect)| (id, camera.rect(rect)))
            .collect();
        tile_arrows(&self.inter_arrows, &tiles)
    }

    /// The camera of what the screen focuses: the overview or one tile.
    fn focused_camera(&self) -> Camera {
        let size = self.stage.size();
        let focus = match &self.zoom {
            PipelinesZoom::Overview => None,
            PipelinesZoom::InsidePipeline { pipeline_id, .. } => Some(pipeline_id),
            PipelinesZoom::InsideDrawing { drawing_id } => Some(drawing_id),
        };
        let Some((index, tile)) = focus.and_then(|id| {
            self.tiles
                .iter()
                .enumerate()
                .find(|(_, tile)| &tile.id == id)
        }) else {
            let rects: Vec<Rect> = self
                .tiles
                .iter()
                .enumerate()
                .map(|(index, tile)| self.tile_rect(index, &tile.id))
                .collect();
            return overview_camera(&rects, size);
        };
        let view = self.tile_view(tile);
        if self.stage.whole {
            return whole_camera(
                self.tile_rect(index, &tile.id),
                view.content,
                view.inner,
                size,
            );
        }
        let active: Vec<Rect> = view
            .graph
            .nodes
            .iter()
            .filter(|node| {
                node.branch_only
                    || tile.node_runtime.get(&node.id).is_some_and(|run| {
                        matches!(
                            run.urgency,
                            Some(
                                TileUrgency::Running
                                    | TileUrgency::NeedsYou
                                    | TileUrgency::Failed
                                    | TileUrgency::WaitingQuota
                            )
                        )
                    })
            })
            .map(|node| node.rect)
            .collect();
        focus_camera(
            self.tile_rect(index, &tile.id),
            view.content,
            view.inner,
            &active,
            size,
        )
    }

    /// What the camera may not lose, in the world: the pipeline in focus, or all of them.
    fn focused_area(&self) -> Option<Rect> {
        let id = match &self.zoom {
            PipelinesZoom::InsidePipeline { pipeline_id, .. } => pipeline_id,
            PipelinesZoom::Overview => return Rect::bounding(self.tile_rects().into_values()),
            PipelinesZoom::InsideDrawing { .. } => return None,
        };
        let index = self.tiles.iter().position(|tile| tile.id == *id)?;
        let view = self.tile_view(&self.tiles[index]);
        let tile = self.tile_rect(index, id);
        let [x, y] = view.inner.point([view.content.x, view.content.y]);
        let s = view.inner.s;
        Some(Rect::new(
            tile.x + x,
            tile.y + y,
            (view.content.w * s).max(1.0),
            (view.content.h * s).max(1.0),
        ))
    }

    /// Holds what the camera looks at on the screen after it moved by hand.
    fn hold_focus(&mut self) {
        if let Some(area) = self.focused_area() {
            self.stage.camera = keep_in_view(self.stage.camera, area, self.stage.size());
        }
    }

    /// Shows the whole pipeline in focus, or every pipeline.
    pub(crate) fn fit(&mut self) {
        self.stage.fly(CameraFlight::FIT);
        self.stage.whole = true;
    }

    /// Moves the camera to where it belongs at `now`. True while something of it moves.
    pub(crate) fn advance_camera(&mut self, now: Instant) -> bool {
        let alone = matches!(self.zoom, PipelinesZoom::InsidePipeline { .. });
        let company = if alone { 0.0 } else { 1.0 };
        let fading = self.stage.company.toward(company, COMPANY_FADE, now);
        let flying = self.move_camera(now);
        let turning = self.turn_blocks(now);
        flying || fading || turning
    }

    /// From far away the blocks are too small to read: the thumbnail takes their place, all of
    /// it at once, so the two are never seen one over the other for long.
    fn turn_blocks(&mut self, now: Instant) -> bool {
        let Some(scale) = self.focused_scale() else {
            self.stage.blocks = Fade::at(0.0);
            return false;
        };
        if self.stage.flying() {
            self.stage.blocks = Fade::at(detail_opacity(scale));
            return false;
        }
        let near = if self.stage.blocks.goal() > 0.5 {
            scale >= BLOCKS_LEAVE
        } else {
            scale >= BLOCKS_RETURN
        };
        let goal = if near { 1.0 } else { 0.0 };
        self.stage.blocks.toward(goal, BLOCKS_FADE, now)
    }

    /// The size of the blocks of the pipeline in focus on the screen.
    fn focused_scale(&self) -> Option<f32> {
        let id = self.selected_pipeline_id()?;
        let index = self.tiles.iter().position(|tile| tile.id == id)?;
        let view = self.tile_view(&self.tiles[index]);
        Some(Projection::new(self.stage.camera, self.tile_rect(index, id), view.inner).scale)
    }

    fn move_camera(&mut self, now: Instant) -> bool {
        let size = self.stage.size();
        if size[0] < 1.0 || size[1] < 1.0 {
            return false;
        }
        if let Some(duration) = self.stage.next_flight.take() {
            let target = self.focused_camera();
            if let PipelinesZoom::InsidePipeline { pipeline_id, .. } = &self.zoom {
                self.stage.subject = Some(pipeline_id.clone());
            }
            if self.stage.placed_for.is_some() {
                self.stage.flight = Some(CameraFlight::new(
                    self.stage.camera,
                    target,
                    size,
                    duration,
                    now,
                ));
            } else {
                self.stage.camera = target;
            }
            self.stage.placed_for = Some(size);
        }
        if let Some(flight) = self.stage.flight {
            let (camera, opacity, done) = flight.sample(now);
            self.stage.camera = camera;
            self.stage.opacity = opacity;
            if done {
                self.stage.flight = None;
            }
            return !done;
        }
        self.stage.opacity = 1.0;
        let resting_overview = self.zoom == PipelinesZoom::Overview && self.stage.drag.is_none();
        if !self.stage.moved_by_hand && (resting_overview || self.stage.placed_for != Some(size)) {
            self.stage.camera = self.focused_camera();
            self.stage.placed_for = Some(size);
        }
        false
    }

    /// Lands an ongoing flight at once: captures and tests look at the resting screen.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn finish_flight(&mut self) {
        self.stage.flight = None;
        self.stage.next_flight = None;
        self.stage.placed_for = None;
        self.stage.moved_by_hand = false;
        self.stage.opacity = 1.0;
        let alone = matches!(self.zoom, PipelinesZoom::InsidePipeline { .. });
        self.stage.company = Fade::at(if alone { 0.0 } else { 1.0 });
        self.stage.blocks = Fade::at(if alone { 1.0 } else { 0.0 });
    }

    /// Whether a drawing is still being flown into: the editor opens once the camera lands.
    pub(crate) fn approaching_drawing(&self) -> bool {
        matches!(self.zoom, PipelinesZoom::InsideDrawing { .. }) && self.stage.flying()
    }
}

impl AppModel {
    /// Asks for the next frame of a pulse, slower than the display.
    pub(crate) fn schedule_canvas_pulse(&mut self, cx: &mut Context<Self>) {
        if self.pipelines_v4.stage.pulse_scheduled || motion::reduced_motion() {
            return;
        }
        self.pipelines_v4.stage.pulse_scheduled = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PULSE_TICK).await;
            this.update(cx, |model, cx| {
                model.pipelines_v4.stage.pulse_scheduled = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn begin_canvas_pan(&mut self, position: Point<Pixels>) {
        let stage = &mut self.pipelines_v4.stage;
        if stage.flying() {
            return;
        }
        stage.drag = Some(CanvasDrag::Pan {
            start: stage.local(position),
            camera: stage.camera,
            moved: false,
        });
    }

    pub(crate) fn begin_tile_drag(&mut self, id: String, position: Point<Pixels>) {
        let stage = &mut self.pipelines_v4.stage;
        if stage.flying() {
            return;
        }
        stage.drag = Some(CanvasDrag::Tile {
            id,
            start: stage.local(position),
            offset: [0.0, 0.0],
            moved: false,
        });
    }

    pub(crate) fn begin_block_drag(
        &mut self,
        pipeline_id: String,
        block_id: String,
        origin: Point2,
        position: Point<Pixels>,
    ) {
        let stage = &mut self.pipelines_v4.stage;
        if stage.flying() {
            return;
        }
        stage.drag = Some(CanvasDrag::Block {
            pipeline_id,
            block_id,
            start: stage.local(position),
            origin,
            moved: false,
        });
    }

    /// A press that moved is a drag, so the click that ends it opens nothing.
    pub(crate) fn canvas_press_moved(&self) -> bool {
        self.pipelines_v4
            .stage
            .drag
            .as_ref()
            .is_some_and(CanvasDrag::moved)
    }

    pub(crate) fn drag_canvas(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let read_only = self.inspected_branch.is_some();
        let state = &mut self.pipelines_v4;
        let point = state.stage.local(position);
        let camera = state.stage.camera;
        let Some(drag) = state.stage.drag.as_mut() else {
            return;
        };
        let start = match drag {
            CanvasDrag::Pan { start, .. }
            | CanvasDrag::Tile { start, .. }
            | CanvasDrag::Block { start, .. } => *start,
        };
        let travel = [point[0] - start[0], point[1] - start[1]];
        if !drag.moved() && travel[0].hypot(travel[1]) < DRAG_THRESHOLD {
            return;
        }
        let mut place = None;
        match drag {
            CanvasDrag::Pan {
                camera: from,
                moved,
                ..
            } => {
                *moved = true;
                state.stage.camera = Camera {
                    x: from.x + travel[0],
                    y: from.y + travel[1],
                    k: from.k,
                };
                state.stage.moved_by_hand = true;
                state.hold_focus();
            }
            CanvasDrag::Tile { offset, moved, .. } => {
                *moved = true;
                if !read_only {
                    *offset = [travel[0] / camera.k, travel[1] / camera.k];
                }
            }
            CanvasDrag::Block {
                pipeline_id,
                block_id,
                origin,
                moved,
                ..
            } => {
                *moved = true;
                place = Some((pipeline_id.clone(), block_id.clone(), *origin));
            }
        }
        if let Some((pipeline_id, block_id, origin)) = place
            && !read_only
            && let Some(tile) = state.tile(&pipeline_id)
        {
            let scale = camera.k * state.tile_view(tile).inner.s;
            state.layout.set_node_pos(
                &pipeline_id,
                &block_id,
                [origin[0] + travel[0] / scale, origin[1] + travel[1] / scale],
            );
        }
        cx.notify();
    }

    /// Ends a drag: a tile snaps to its cell, a block keeps its place, a pan may have crossed
    /// into or out of a pipeline.
    pub(crate) fn drop_canvas_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.pipelines_v4.stage.drag.take() else {
            return;
        };
        if !drag.moved() {
            return;
        }
        match drag {
            CanvasDrag::Pan { .. } => self.follow_camera_focus(cx),
            CanvasDrag::Tile { id, offset, .. } => {
                let Some(index) = self.pipelines_v4.tiles.iter().position(|t| t.id == id) else {
                    return;
                };
                let world = self.pipelines_v4.tile_rect(index, &id);
                let dropped = Rect::new(world.x + offset[0], world.y + offset[1], world.w, world.h);
                let (column, row) = nearest_cell(dropped);
                if self.inspected_branch.is_none() {
                    self.swap_pipelines_tile_cell(&id, column, row, cx);
                }
            }
            CanvasDrag::Block { .. } => {
                if self.inspected_branch.is_none() {
                    self.persist_pipelines_local_layout(cx);
                }
                // The tile grows with its blocks; the block just dropped must not jump.
                self.pipelines_v4.stage.moved_by_hand = true;
            }
        }
        cx.notify();
    }

    /// The wheel pans the canvas; with `Ctrl` it zooms around the pointer.
    pub(crate) fn scroll_pipelines_canvas(
        &mut self,
        event: &ScrollWheelEvent,
        cx: &mut Context<Self>,
    ) {
        if self.pipelines_v4.stage.flying() {
            return;
        }
        let [dx, dy] = match event.delta {
            ScrollDelta::Pixels(delta) => [f32::from(delta.x), f32::from(delta.y)],
            ScrollDelta::Lines(delta) => [delta.x * 48.0, delta.y * 48.0],
        };
        let anchor = self.pipelines_v4.stage.local(event.position);
        if event.modifiers.control || event.modifiers.platform {
            self.zoom_pipelines_canvas((dy * 0.0022).exp(), Some(anchor), cx);
            return;
        }
        let (dx, dy) = if event.modifiers.shift && dx == 0.0 {
            (dy, 0.0)
        } else {
            (dx, dy)
        };
        let stage = &mut self.pipelines_v4.stage;
        stage.camera.x += dx;
        stage.camera.y += dy;
        stage.moved_by_hand = true;
        self.pipelines_v4.hold_focus();
        self.follow_camera_focus(cx);
        cx.notify();
    }

    /// Zooms by `factor` around `anchor`, or around the middle of the canvas.
    pub(crate) fn zoom_pipelines_canvas(
        &mut self,
        factor: f32,
        anchor: Option<Point2>,
        cx: &mut Context<Self>,
    ) {
        if self.pipelines_v4.stage.flying() {
            return;
        }
        let area = self.pipelines_v4.focused_area();
        let stage = &mut self.pipelines_v4.stage;
        let size = stage.size();
        // Zooming out stops at a good look from far: from inside, `Esc` goes back to them all.
        let factor = area.map_or(factor, |area| {
            let least = farthest_zoom(area, size).min(stage.camera.k) / stage.camera.k;
            factor.max(least)
        });
        stage.camera = stage
            .camera
            .zoomed_at(factor, anchor.unwrap_or([size[0] * 0.5, size[1] * 0.5]));
        stage.moved_by_hand = true;
        self.pipelines_v4.hold_focus();
        self.follow_camera_focus(cx);
        cx.notify();
    }

    /// Zooming in by hand enters a pipeline too: the breadcrumb, the tabs and the panel follow
    /// what the camera is looking at (`N175`). Nothing done by hand leaves one: a pipeline in
    /// focus is alone on its canvas.
    fn follow_camera_focus(&mut self, cx: &mut Context<Self>) {
        if self.pipelines_v4.zoom != PipelinesZoom::Overview {
            return;
        }
        let [width, height] = self.pipelines_v4.stage.size();
        let middle = [width * 0.5, height * 0.5];
        let near = self
            .pipelines_v4
            .placed_tiles()
            .into_iter()
            .find(|tile| tile.projection.scale >= BLOCKS_RETURN && tile.rect.contains(middle))
            .map(|tile| tile.id)
            .filter(|id| {
                self.pipelines_v4
                    .tile(id)
                    .is_some_and(|tile| tile.kind != GridTileKind::ArchitectureDrawing)
            });
        if let Some(id) = near {
            self.focus_pipeline_in_v4(id, None, cx);
        }
    }

    /// The pointer moved over the overview: the link it is on says its name.
    pub(crate) fn point_at_link(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let state = &self.pipelines_v4;
        let still = state.zoom == PipelinesZoom::Overview
            && !state.stage.flying()
            && state.stage.drag.is_none();
        let link = still
            .then(|| arrow_at(&state.arrows_on_screen(), state.stage.local(position)))
            .flatten();
        if self.pipelines_v4.stage.hovered_link != link {
            self.pipelines_v4.stage.hovered_link = link;
            cx.notify();
        }
    }
}
