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
    detail_opacity, focus_camera, nearest_cell, overview_camera, tile_rect,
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

    pub(crate) fn flying(&self) -> bool {
        self.flight.is_some() || self.next_flight.is_some()
    }

    /// Starts a flight to whatever the screen now focuses. A screen that was never painted has
    /// nowhere to fly from: the camera is placed there at once.
    pub(crate) fn fly(&mut self, duration: Duration) {
        self.next_flight = Some(duration);
        self.moved_by_hand = false;
        self.drag = None;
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
        self.tiles
            .iter()
            .enumerate()
            .filter_map(|(index, tile)| {
                let world = self.tile_rect(index, &tile.id);
                let rect = self.stage.camera.rect(world);
                rect.intersects(screen).then(|| {
                    let view = self.tile_view(tile);
                    let projection = Projection::new(self.stage.camera, world, view.inner);
                    let passing = self.stage.flying()
                        && self
                            .stage
                            .subject
                            .as_ref()
                            .is_some_and(|subject| *subject != tile.id);
                    PlacedTile {
                        index,
                        id: tile.id.clone(),
                        rect,
                        projection,
                        detail: if passing {
                            0.0
                        } else {
                            detail_opacity(projection.scale)
                        },
                        view,
                    }
                })
            })
            .collect()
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

    /// Moves the camera to where it belongs at `now`. True while a flight is in the air.
    pub(crate) fn advance_camera(&mut self, now: Instant) -> bool {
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
    pub(crate) fn finish_flight(&mut self) {
        self.stage.flight = None;
        self.stage.next_flight = None;
        self.stage.placed_for = None;
        self.stage.moved_by_hand = false;
        self.stage.opacity = 1.0;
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
        let stage = &mut self.pipelines_v4.stage;
        if stage.flying() {
            return;
        }
        let [width, height] = stage.size();
        stage.camera = stage
            .camera
            .zoomed_at(factor, anchor.unwrap_or([width * 0.5, height * 0.5]));
        stage.moved_by_hand = true;
        self.follow_camera_focus(cx);
        cx.notify();
    }

    /// Zooming by hand enters and leaves pipelines too: the breadcrumb, the tabs and the panel
    /// follow what the camera is looking at (`N175`).
    fn follow_camera_focus(&mut self, cx: &mut Context<Self>) {
        let [width, height] = self.pipelines_v4.stage.size();
        let middle = [width * 0.5, height * 0.5];
        let near = self
            .pipelines_v4
            .placed_tiles()
            .into_iter()
            .find(|tile| tile.rect.contains(middle))
            .map(|tile| (tile.index, tile.detail));
        let inside = match &self.pipelines_v4.zoom {
            PipelinesZoom::InsidePipeline { pipeline_id, .. } => Some(pipeline_id.clone()),
            _ => None,
        };
        match near {
            Some((index, detail)) if detail >= 1.0 => {
                let tile = &self.pipelines_v4.tiles[index];
                if tile.kind != GridTileKind::ArchitectureDrawing
                    && inside.as_deref() != Some(tile.id.as_str())
                {
                    let id = tile.id.clone();
                    self.focus_pipeline_in_v4(id, None, cx);
                }
            }
            Some((_, detail)) if detail > 0.0 => {}
            _ => {
                if inside.is_some() {
                    self.leave_pipeline_in_v4(cx);
                }
            }
        }
    }
}
