//! The unified `Pipelines` screen (`N179`): one canvas where every pipeline and drawing of the
//! project is a tile (`N171`, `N184`), links between them are arrows (`N172`) and entering one is
//! a zoom flight (`N175`), next to the `Terminals` and `Resources` tabs.
//!
//! The canvas is painted in layers, all from the same camera: the dot grid, the tiles, the
//! lines, the blocks, the arrows between pipelines, the headers and the floating bars.

use std::time::Instant;

use gpui::{
    AnyElement, Context, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, SharedString,
    Window, canvas, div, prelude::*, px,
};

use super::blocks::{self, BlockFrame};
use super::stage::{CanvasDrag, PlacedTile};
use super::thumb::{self, faded};
use super::world::{
    self, EdgeKind, NodeShape, curve_direction, curve_point, edge_label_width, map_curve,
};
use super::{
    GridTileKind, LinkMode, PipelineTileEntry, PipelinesTab, PipelinesZoom, TileUrgency, notices,
    resources_tab, terminals_tab,
};
use crate::app_model::{AppModel, AppView};
use crate::appearance::geometry::Surface;
use crate::icons::Icon;
use crate::motion;
use crate::theme;
use crate::widgets::{StateMark, icon, info_tip, state_mark, text_tooltip};

/// Tiles narrower than this keep only their state and name in the header.
const COMPACT_HEAD: f32 = 176.0;
/// And narrower than this write the name a little smaller.
const SMALL_HEAD: f32 = 110.0;
const NARROW_HEAD: f32 = 262.0;
/// How long the dot of a handoff takes to cross its line (`N162`).
const HANDOFF_SECONDS: f32 = 0.3;

pub(crate) fn state_of(urgency: TileUrgency) -> StateMark {
    match urgency {
        TileUrgency::NeedsYou => StateMark::NeedsYou,
        TileUrgency::Failed => StateMark::Failed,
        TileUrgency::Running => StateMark::Running,
        TileUrgency::WaitingQuota => StateMark::WaitingQuota,
        TileUrgency::Done => StateMark::Done,
        TileUrgency::Idle => StateMark::Never,
    }
}

/// The three tabs of the screen, on the shell's top line beside the breadcrumb.
pub(crate) fn topline_tabs(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let active = model.pipelines_v4.active_tab;
    let terminals = model.pipelines_v4.terminal_tiles.len();
    let tab = |tab: PipelinesTab, cx: &mut Context<AppModel>| {
        let selector = format!("pipelines-tab:{}", tab.id());
        let selected = tab == active;
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .tab_index(0)
            .h(px(24.0))
            .px(px(10.0))
            .rounded(px(5.0))
            .control_corners()
            .border_1()
            .border_color(gpui::transparent_black())
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(12.5))
            .cursor_pointer()
            .text_color(if selected {
                theme::text()
            } else {
                theme::text_muted()
            })
            .when(selected, |tab| {
                tab.bg(theme::surface())
                    .border_color(theme::border_strong())
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(!selected, |tab| {
                tab.hover(|style| style.text_color(theme::text()))
            })
            .focus_visible(|style| style.border_color(theme::accent()))
            .on_click(cx.listener(move |model, _, _, cx| model.select_pipelines_tab(tab, cx)))
            .child(tab.label())
            .when(tab == PipelinesTab::Terminals && terminals > 0, |tab| {
                tab.child(
                    div()
                        .font_family(theme::code_font())
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(terminals.to_string()),
                )
            })
    };
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .p(px(2.0))
                .rounded(px(7.0)).card_corners()
                .border_1()
                .border_color(theme::border()).frame()
                .bg(theme::surface_raised())
                .flex()
                .items_center()
                .gap(px(2.0))
                .child(tab(PipelinesTab::Canvas, cx))
                .child(tab(PipelinesTab::Terminals, cx))
                .child(tab(PipelinesTab::Resources, cx)),
        )
        .child(info_tip(
            "pipelines-tabs",
            "Canvas shows the project's pipelines and drawings. Terminals shows every command line at once. Resources shows what each one uses.",
        ))
        .into_any_element()
}

pub(crate) fn pipelines_screen(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let body = match model.pipelines_v4.active_tab {
        PipelinesTab::Terminals => terminals_tab::terminals_tab_panel(model, cx),
        PipelinesTab::Resources => resources_tab::resources_tab_panel(model, cx),
        PipelinesTab::Canvas => canvas_tab(model, window, cx),
    };
    div()
        .id("agents-panel")
        .debug_selector(|| "agents-panel".into())
        .relative()
        .overflow_hidden()
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(
            if model.pipelines_v4.active_tab == PipelinesTab::Canvas
                && !crate::appearance::profiles::active().is_v4()
            {
                theme::canvas()
            } else {
                theme::bg()
            },
        )
        .child(body)
        .children(
            model
                .pipelines_v4
                .resource_confirm
                .clone()
                .map(|confirm| resources_tab::confirm_dialog(&confirm, cx)),
        )
        .into_any_element()
}

fn canvas_tab(model: &mut AppModel, window: &mut Window, cx: &mut Context<AppModel>) -> AnyElement {
    // Without the right panel the Companion's button takes the bottom right corner.
    let corner_taken = crate::context_rail::effective_collapsed(model, window, cx).0;
    if model.pipelines_v4.open_new_drawing {
        model.follow_new_drawing(cx);
    }
    let now = Instant::now();
    let flying = model.pipelines_v4.advance_camera(now);
    if flying || model.pipelines_v4.handoff_in_flight(now) {
        window.request_animation_frame();
    } else if model.pipelines_v4.has_live_canvas_motion() {
        model.schedule_canvas_pulse(cx);
    }
    if matches!(model.pipelines_v4.zoom, PipelinesZoom::InsideDrawing { .. })
        && !model.pipelines_v4.approaching_drawing()
    {
        if model.pipelines_v4.frame_drawing {
            cx.on_next_frame(window, |model, _, cx| model.frame_opened_drawing(cx));
        }
        model.canvas.corner_taken = corner_taken;
        model.canvas.floating_bars = true;
        return drawing_editor(model, cx);
    }

    let zoom_right = if corner_taken { 144.0 } else { 12.0 };
    let inside = model.pipelines_v4.selected_pipeline_id().map(str::to_owned);
    let placed = model.pipelines_v4.placed_tiles();
    let bounds = model.pipelines_v4.stage.bounds.clone();
    let measured = bounds.clone();
    let app = cx.entity().downgrade();
    let camera = model.pipelines_v4.stage.camera;
    let dragging = model.pipelines_v4.stage.drag.is_some();
    let panning = matches!(
        model.pipelines_v4.stage.drag,
        Some(CanvasDrag::Pan { moved: true, .. })
    );

    div()
        .id("agents-canvas")
        .debug_selector(|| "agents-canvas".into())
        .relative()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .when(panning, |area| area.cursor_grabbing())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, event: &MouseDownEvent, _, _| {
                model.begin_canvas_pan(event.position);
            }),
        )
        .when(!dragging && inside.is_none(), |area| {
            area.on_mouse_move(cx.listener(|model, event: &MouseMoveEvent, _, cx| {
                model.point_at_link(event.position, cx);
            }))
        })
        .when(dragging, |area| {
            area.on_mouse_move(cx.listener(|model, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    model.drag_canvas(event.position, cx);
                } else {
                    model.drop_canvas_drag(cx);
                }
            }))
        })
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|model, _, _, cx| model.drop_canvas_drag(cx)),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|model, _, _, cx| model.drop_canvas_drag(cx)),
        )
        .on_scroll_wheel(cx.listener(|model, event, _, cx| {
            model.scroll_pipelines_canvas(event, cx);
        }))
        .child(
            canvas(
                move |area, _, cx| {
                    if measured.get() != area {
                        measured.set(area);
                        cx.defer(move |cx| {
                            app.update(cx, |_, cx| cx.notify()).ok();
                        });
                    }
                },
                move |area, _, window, _| thumb::paint_grid(window, area, camera),
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .id(if inside.is_some() {
                    "pipelines-v4-inside"
                } else {
                    "pipelines-v4-overview"
                })
                .debug_selector({
                    let inside = inside.is_some();
                    move || {
                        if inside {
                            "pipelines-v4-inside".into()
                        } else {
                            "pipelines-v4-overview".into()
                        }
                    }
                })
                .absolute()
                .inset_0()
                .opacity(model.pipelines_v4.stage.opacity)
                .children(
                    placed
                        .iter()
                        .map(|tile| tile_frame(model, tile, inside.as_deref(), cx)),
                )
                .child(lines_layer(model, &placed, now))
                .children(
                    placed
                        .iter()
                        .filter(|tile| tile.detail > 0.0)
                        .flat_map(|tile| tile_blocks(model, tile, now, cx)),
                )
                .children(arrows_layer(model))
                .children(
                    placed
                        .iter()
                        .filter(|tile| inside.as_deref() != Some(tile.id.as_str()))
                        .filter_map(|tile| tile_head(model, tile, cx)),
                )
                .children(link_name(model)),
        )
        .child(toolbar(model, inside.as_deref(), cx))
        .when(
            !model.pipelines_v4.has_dialog() && !model.pipelines_v4.tiles.is_empty(),
            |area| {
                area.child(legend(inside.is_some())).child(zoom_box(
                    model,
                    &placed,
                    inside.as_deref(),
                    zoom_right,
                    cx,
                ))
            },
        )
        .child(notices::notices(model, inside.as_deref(), cx))
        .when(model.pipelines_v4.tiles.is_empty(), |area| {
            area.child(empty_canvas(model, cx))
        })
        .into_any_element()
}

fn empty_canvas(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let has_project = model.workspace.read(cx).project_id.is_some();
    div()
        .absolute()
        .inset_0()
        .flex()
        .child(crate::widgets::empty_panel(
            Icon::Workflow,
            if has_project {
                "No pipeline yet"
            } else {
                "Open a project to see its pipelines"
            },
            if has_project {
                "Create the first one above. Features still go through the Forge."
            } else {
                "Pipelines and drawings live with their project."
            },
        ))
        .into_any_element()
}

// ------------------------------------------------------------------ tiles

fn tile_frame(
    model: &AppModel,
    placed: &PlacedTile,
    inside: Option<&str>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let tile = &model.pipelines_v4.tiles[placed.index];
    let rect = placed.rect;
    let drawing = tile.kind == GridTileKind::ArchitectureDrawing;
    let current = model.pipelines_v4.current_pipeline() == Some(tile.id.as_str());
    let read_only = model.inspected_branch.is_some();
    let detailed = placed.detail >= 1.0;
    let ground = detailed || inside == Some(tile.id.as_str());
    let link = model.pipelines_v4.link_mode.as_ref();
    let link_source = matches!(link, Some(LinkMode::From(id)) if *id == tile.id);
    let dragging = matches!(
        &model.pipelines_v4.stage.drag,
        Some(CanvasDrag::Tile { id, moved: true, .. }) if *id == tile.id
    );
    let selector = format!("pipeline-tile:{}", tile.id);
    let (press, open) = (tile.id.clone(), tile.id.clone());
    let scale = (rect.w / world::TILE_WIDTH).min(1.6);
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.w))
        .h(px(rect.h))
        .rounded(px(if crate::appearance::profiles::active().is_v4() {
            (16.0 * scale).clamp(7.0, 16.0)
        } else {
            crate::appearance::geometry::card_radius(16.0) * scale.min(1.0)
        }))
        // Inside a pipeline the canvas is its ground: its frame goes away with its neighbours.
        .opacity(model.pipelines_v4.stage.company())
        .border_1()
        .border_color(if link_source || dragging {
            theme::accent()
        } else if current {
            theme::mix(theme::accent(), theme::border(), 0.75)
        } else {
            theme::border_strong()
        })
        .when(read_only || drawing || link_source, |frame| {
            frame.border_dashed()
        })
        // The graph strokes are calibrated on canvas. Its frame and its
        // background share a camera, so zoom cannot change the ground.
        .bg(if crate::appearance::profiles::active().is_v4() {
            faded(theme::surface(), if detailed { 0.25 } else { 0.72 })
        } else {
            theme::canvas()
        })
        .when(dragging, |frame| frame.shadow(theme::card_shadow()))
        // Up close the frame is only the ground under the blocks: the canvas takes the press.
        .when(!ground, |frame| {
            frame
                .tab_index(0)
                .cursor_pointer()
                .hover(|style| style.border_color(theme::text_muted()))
                .focus_visible(|style| style.border_color(theme::accent()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        model.begin_tile_drag(press.clone(), event.position);
                    }),
                )
                .on_click(cx.listener(move |model, _, _, cx| {
                    if model.canvas_press_moved() {
                        return;
                    }
                    if model.pipelines_v4.link_mode.is_some() {
                        model.pick_pipeline_to_link(&open, cx);
                    } else {
                        model.open_pipeline_in_v4(open.clone(), None, cx);
                    }
                }))
        })
        .when(inside.is_none() && tile.is_empty() && !drawing, |frame| {
            frame.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .text_color(theme::text_subtle())
                    .child(if tile.problems.is_empty() {
                        "Empty pipeline"
                    } else {
                        "The file has errors"
                    }),
            )
        })
        .into_any_element()
}

fn edge_stroke(scale: f32, has_run: bool, lit: bool, is_v4: bool) -> (f32, f32) {
    let base = (1.6 * scale).clamp(1.0, 2.0);
    if is_v4 {
        return (base, if lit { 1.0 } else { 0.55 });
    }
    let width = if !has_run {
        base
    } else if lit {
        (2.4 * scale).clamp(1.6, 2.8)
    } else {
        (1.05 * scale).clamp(1.0, 1.25)
    };
    (width, 1.0)
}

/// Every line under the blocks: thumbnails far away, links up close, drawings at any distance.
fn lines_layer(model: &AppModel, placed: &[PlacedTile], now: Instant) -> AnyElement {
    struct TileLines {
        tile: PlacedTile,
        drawing: Option<std::sync::Arc<ikore_core::companion_drawings::CanvasSceneV1>>,
        has_run: bool,
        lit: Vec<bool>,
        handoffs: Vec<(usize, usize)>,
    }
    let handoff = model.pipelines_v4.handoff_progress(now);
    let camera_k = model.pipelines_v4.stage.camera.k;
    let lines: Vec<TileLines> = placed
        .iter()
        .map(|tile| {
            let entry = &model.pipelines_v4.tiles[tile.index];
            let reached = |index: usize| {
                let node = &tile.view.graph.nodes[index];
                entry
                    .node_runtime
                    .get(&node.id)
                    .and_then(|run| run.urgency)
                    .unwrap_or(TileUrgency::Idle)
            };
            let has_run = entry.has_run();
            let index_of = |id: &str| tile.view.graph.nodes.iter().position(|n| n.id == id);
            TileLines {
                drawing: entry.drawing.clone(),
                has_run,
                lit: tile
                    .view
                    .graph
                    .edges
                    .iter()
                    .map(|edge| {
                        !has_run
                            || (reached(edge.from) == TileUrgency::Done
                                && reached(edge.to) != TileUrgency::Idle)
                    })
                    .collect(),
                handoffs: entry
                    .node_runtime
                    .iter()
                    .filter_map(|(from, run)| {
                        Some((
                            index_of(from)?,
                            index_of(run.active_handoff_to.as_deref()?)?,
                        ))
                    })
                    .collect(),
                tile: PlacedTile {
                    index: tile.index,
                    id: tile.id.clone(),
                    rect: tile.rect,
                    projection: tile.projection,
                    detail: tile.detail,
                    presence: tile.presence,
                    view: tile.view.clone(),
                },
            }
        })
        .collect();
    canvas(
        |_, _, _| (),
        move |area, _, window, _| {
            let origin = [f32::from(area.origin.x), f32::from(area.origin.y)];
            let corner = |tile: &PlacedTile| [origin[0] + tile.rect.x, origin[1] + tile.rect.y];
            // Every link of every tile, then the outlines, then the shapes: three passes instead
            // of three for each icon.
            let (mut links, mut outlines) = (thumb::Lines::default(), thumb::Lines::default());
            let mut dots = Vec::new();
            for TileLines {
                tile,
                drawing,
                has_run,
                lit,
                handoffs,
            } in &lines
            {
                let place = |point: world::Point2| {
                    let [x, y] = tile.projection.point(point);
                    [origin[0] + x, origin[1] + y]
                };
                if let Some(scene) = drawing.as_ref().filter(|_| tile.presence > 0.5) {
                    thumb::drawing_lines(&mut links, origin, tile.projection, scene);
                    continue;
                }
                let graph = &tile.view.graph;
                if tile.detail < 1.0 {
                    let (at, thumbnail) = (corner(tile), &tile.view.thumbnail);
                    let alpha = (1.0 - tile.detail) * tile.presence;
                    thumb::thumbnail_links(
                        &mut links,
                        at,
                        camera_k,
                        thumbnail,
                        &graph.nodes,
                        alpha,
                    );
                    thumb::thumbnail_outlines(
                        &mut outlines,
                        at,
                        camera_k,
                        thumbnail,
                        &graph.nodes,
                        alpha,
                    );
                }
                if tile.detail <= 0.0 {
                    continue;
                }
                let head = (9.0 * tile.projection.scale).max(5.0);
                let is_v4 = crate::appearance::profiles::active().is_v4();
                for (index, edge) in graph.edges.iter().enumerate() {
                    let curve = map_curve(edge.curve, place);
                    let (width, edge_alpha) =
                        edge_stroke(tile.projection.scale, *has_run, lit[index], is_v4);
                    let color = faded(
                        match edge.kind {
                            EdgeKind::Consultation => theme::purple(),
                            _ if edge.cross_project => theme::warning(),
                            _ => theme::edge(),
                        },
                        tile.detail * tile.presence * edge_alpha,
                    );
                    let dash = (edge.kind == EdgeKind::Consultation).then_some([5.0, 4.0]);
                    links.curve(&curve, width, color, dash);
                    links.arrow_head(curve[3], curve_direction(&curve, 1.0), head, color);
                    if edge.kind == EdgeKind::Consultation {
                        let [dx, dy] = curve_direction(&curve, 0.0);
                        links.arrow_head(curve[0], [-dx, -dy], head, color);
                    }
                    if let Some(progress) = handoff
                        && handoffs.contains(&(edge.from, edge.to))
                    {
                        let radius = (4.5 * tile.projection.scale).max(3.0);
                        dots.push((curve_point(&curve, progress), radius));
                    }
                }
            }
            links.paint(window);
            outlines.paint(window);
            for TileLines { tile, drawing, .. } in &lines {
                if let Some(scene) = drawing.as_ref().filter(|_| tile.presence > 0.5) {
                    thumb::drawing_shapes(window, origin, tile.projection, scene);
                } else if tile.detail < 1.0 {
                    thumb::thumbnail_icons(
                        window,
                        corner(tile),
                        camera_k,
                        &tile.view.thumbnail,
                        &tile.view.graph.nodes,
                        (1.0 - tile.detail) * tile.presence,
                    );
                }
            }
            for (dot, radius) in dots {
                window.paint_quad(
                    gpui::fill(
                        gpui::Bounds::new(
                            gpui::point(px(dot[0] - radius), px(dot[1] - radius)),
                            gpui::size(px(radius * 2.0), px(radius * 2.0)),
                        ),
                        theme::running(),
                    )
                    .corner_radii(px(radius)),
                );
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn tile_blocks(
    model: &AppModel,
    placed: &PlacedTile,
    now: Instant,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let tile = &model.pipelines_v4.tiles[placed.index];
    let Some(file) = &tile.file else {
        return Vec::new();
    };
    let scale = placed.projection.scale;
    let flying = model.pipelines_v4.stage.flying();
    let [width, height] = model.pipelines_v4.stage.size();
    let screen = world::Rect::new(0.0, 0.0, width, height).inflated(40.0);
    let pulse = if motion::reduced_motion() {
        0.6
    } else {
        let seconds = now
            .saturating_duration_since(model.pipelines_v4.stage.clock)
            .as_secs_f32();
        0.5 + 0.5 * (seconds * std::f32::consts::TAU / 1.5).sin()
    };
    let selected = model
        .pipelines_v4
        .selected_node
        .as_ref()
        .filter(|(pipeline, _)| *pipeline == tile.id)
        .map(|(_, block)| block.as_str());
    let mut elements = Vec::new();
    for edge in &placed.view.graph.edges {
        let Some(label) = &edge.label else {
            continue;
        };
        let [x, y] = placed.projection.point(edge.label_at);
        let width = edge_label_width(label) * scale;
        let height = world::EDGE_LABEL_HEIGHT * scale;
        if !world::Rect::new(x - width * 0.5, y - height * 0.5, width, height).intersects(screen) {
            continue;
        }
        elements.push(
            div()
                .absolute()
                .left(px(x - width * 0.5))
                .top(px(y - height * 0.5))
                .w(px(width))
                .h(px(height))
                .opacity(placed.detail * placed.presence)
                .rounded(px(5.0 * scale))
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::surface())
                .flex()
                .items_center()
                .justify_center()
                .font_family(theme::code_font())
                .text_size(blocks::type_size(10.5 * scale, flying))
                .text_color(theme::words(match edge.kind {
                    EdgeKind::Consultation => theme::purple(),
                    _ if edge.cross_project => theme::warning(),
                    _ => theme::text_muted(),
                }))
                .child(label.clone())
                .into_any_element(),
        );
    }
    for node in &placed.view.graph.nodes {
        let rect = placed.projection.rect(node.rect);
        if !rect.intersects(screen) {
            continue;
        }
        let frame = BlockFrame {
            rect,
            scale,
            opacity: placed.detail * placed.presence,
            pulse,
            selected: selected == Some(node.id.as_str()),
            dragging: matches!(
                &model.pipelines_v4.stage.drag,
                Some(CanvasDrag::Block { pipeline_id, block_id, moved: true, .. })
                    if *pipeline_id == tile.id && *block_id == node.id
            ),
            read_only: model.inspected_branch.is_some(),
            flying,
        };
        let element = if node.shape == NodeShape::Action {
            file.actions
                .iter()
                .find(|action| action.id.as_str() == node.id)
                .map(|action| blocks::action_block(tile, action.action, node, &frame, cx))
        } else {
            file.agents
                .iter()
                .find(|agent| agent.id.as_str() == node.id)
                .map(|agent| {
                    blocks::agent_block(
                        tile,
                        agent,
                        node,
                        placed
                            .view
                            .parallel
                            .get(&node.id)
                            .copied()
                            .unwrap_or(super::ParallelKind::Sequential),
                        placed.view.overlaps.get(&node.id).map(String::as_str),
                        &frame,
                        cx,
                    )
                })
        };
        elements.extend(element);
    }
    elements
}

/// The header of a tile keeps its size on screen: state, name, kind and what is going on.
fn tile_head(
    model: &AppModel,
    placed: &PlacedTile,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let rect = placed.rect;
    if rect.w < 96.0 {
        return None;
    }
    let tile = &model.pipelines_v4.tiles[placed.index];
    let drawing = tile.kind == GridTileKind::ArchitectureDrawing;
    let k = model.pipelines_v4.stage.camera.k;
    let selector = format!("pipeline-tile-head:{}", tile.id);
    let group = SharedString::from(selector.clone());
    let (press, open) = (tile.id.clone(), tile.id.clone());
    let width = rect.w - 12.0;
    let changed = model.inspected_branch.is_some() && tile.changed_on_branch;
    Some(
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .opacity(model.pipelines_v4.stage.company())
            .group(group.clone())
            .absolute()
            .left(px((rect.x + 6.0).round()))
            .top(px((rect.y
                + ((world::TILE_HEAD * k - 24.0) * 0.5).max(4.0))
            .round()))
            .w(px(width))
            .h(px(24.0))
            .px(px(6.0))
            .rounded(px(7.0))
            .control_corners()
            .flex()
            .items_center()
            .gap(px(6.0))
            .overflow_hidden()
            .cursor_pointer()
            .hover(|style| style.bg(theme::hover_bg()))
            .tooltip(text_tooltip(head_tip(tile)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    model.begin_tile_drag(press.clone(), event.position);
                }),
            )
            .on_click(cx.listener(move |model, _, _, cx| {
                if model.canvas_press_moved() {
                    return;
                }
                if model.pipelines_v4.link_mode.is_some() {
                    model.pick_pipeline_to_link(&open, cx);
                } else {
                    model.open_pipeline_in_v4(open.clone(), None, cx);
                }
            }))
            .child(if drawing {
                icon(Icon::Pencil, px(13.0), theme::warning()).into_any_element()
            } else {
                state_mark(
                    format!("tile-state:{}", tile.id),
                    state_of(tile.urgency),
                    px(14.0),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(if width < SMALL_HEAD { 11.5 } else { 12.5 }))
                    .font_weight(theme::strong())
                    .text_color(theme::text())
                    .child(tile.title.clone()),
            )
            .when(width < COMPACT_HEAD && is_yours(tile), |head| {
                // No room for the words: the colour of `yours` says it, as the legend does.
                head.child(div().flex_1()).child(
                    div()
                        .id(SharedString::from(format!("tile-yours:{}", tile.id)))
                        .flex_shrink_0()
                        .size(px(7.0))
                        .rounded(px(2.0))
                        .bg(theme::purple())
                        .tooltip(text_tooltip("Made by you")),
                )
            })
            .when(width >= COMPACT_HEAD, |head| {
                head.child(kind_badge(tile))
                    .when(changed, |head| head.child(badge("changed", theme::needs())))
            })
            .when(width >= NARROW_HEAD, |head| {
                head.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(theme::text_muted())
                        .child(tile.header_badge.clone()),
                )
            })
            .when(!drawing && width >= COMPACT_HEAD, |head| {
                head.when(width < NARROW_HEAD, |head| head.child(div().flex_1()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .gap(px(2.0))
                            .when(crate::appearance::profiles::active().is_v4(), |row| {
                                row.invisible()
                                    .group_hover(group.clone(), |style| style.visible())
                            })
                            .child(head_jump(
                                group.clone(),
                                &tile.id,
                                "pulsations",
                                Icon::Activity,
                                "See its runs in Pulsations",
                                AppView::Pulsations,
                                cx,
                            ))
                            .child(head_jump(
                                group.clone(),
                                &tile.id,
                                "forge",
                                Icon::Hammer,
                                "See its features in the Forge",
                                AppView::Forge,
                                cx,
                            )),
                    )
            })
            .into_any_element(),
    )
}

fn head_tip(tile: &PipelineTileEntry) -> String {
    let kind = match tile.kind {
        GridTileKind::DefaultPipeline if tile.is_default_copy => "your copy of a default",
        GridTileKind::DefaultPipeline => "comes with the app",
        GridTileKind::UserPipeline => "created by you",
        GridTileKind::ArchitectureDrawing => "architecture drawing",
    };
    format!("{} · {kind} · {}", tile.title, tile.header_badge)
}

fn head_jump(
    group: SharedString,
    tile: &str,
    name: &'static str,
    glyph: Icon,
    tip: &'static str,
    view: AppView,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let selector = format!("tile-jump-{name}:{tile}");
    let tile = tile.to_owned();
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .size(px(20.0))
        .rounded(px(5.0))
        .control_corners()
        .reveal_action(group)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_raised()))
        .tooltip(text_tooltip(tip))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |model, _, window, cx| {
            cx.stop_propagation();
            model.jump_from_tile(&tile, view, window, cx);
        }))
        .child(icon(glyph, px(13.0), theme::text_muted()))
        .into_any_element()
}

fn badge(text: &'static str, ink: gpui::Rgba) -> AnyElement {
    div()
        .flex_shrink_0()
        .h(px(17.0))
        .px(px(5.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(theme::mix(ink, theme::border(), 0.45))
        .flex()
        .items_center()
        .text_size(px(10.5))
        .text_color(theme::words(ink))
        .child(text)
        .into_any_element()
}

fn is_yours(tile: &PipelineTileEntry) -> bool {
    tile.is_default_copy || tile.kind == GridTileKind::UserPipeline
}

pub(crate) fn kind_badge(tile: &PipelineTileEntry) -> AnyElement {
    match tile.kind {
        GridTileKind::DefaultPipeline if !tile.is_default_copy => {
            badge("default", theme::text_muted())
        }
        GridTileKind::DefaultPipeline => badge("your copy", theme::purple()),
        GridTileKind::UserPipeline => badge("yours", theme::purple()),
        GridTileKind::ArchitectureDrawing => badge("drawing", theme::warning()),
    }
}

// ------------------------------------------------------------------ links between pipelines

fn arrows_layer(model: &AppModel) -> Option<AnyElement> {
    let company = model.pipelines_v4.stage.company();
    if company <= 0.01 {
        return None;
    }
    let links = &model.pipelines_v4.inter_arrows;
    let arrows = model.pipelines_v4.arrows_on_screen();
    if arrows.is_empty() {
        return None;
    }
    let hovered = model.pipelines_v4.stage.hovered_link;
    // Quiet lines: the one under the pointer comes forward and says its name.
    let lines: Vec<(world::Curve, bool, f32, gpui::Rgba)> = arrows
        .iter()
        .map(|arrow| {
            let (width, strength) = match hovered {
                Some(index) if index == arrow.index => (2.6, 1.0),
                Some(_) => (1.7, 0.4),
                None => (1.7, 0.8),
            };
            let ink = faded(theme::accent(), strength * company);
            (arrow.curve, links[arrow.index].bidirectional, width, ink)
        })
        .collect();
    Some(
        canvas(
            |_, _, _| (),
            move |area, _, window, _| {
                let origin = [f32::from(area.origin.x), f32::from(area.origin.y)];
                let mut arrows = thumb::Lines::default();
                for (curve, both, width, color) in &lines {
                    let curve = map_curve(*curve, |[x, y]| [origin[0] + x, origin[1] + y]);
                    arrows.curve(&curve, *width, *color, None);
                    arrows.arrow_head(curve[3], curve_direction(&curve, 1.0), 8.0, *color);
                    if *both {
                        let [dx, dy] = curve_direction(&curve, 0.0);
                        arrows.arrow_head(curve[0], [-dx, -dy], 8.0, *color);
                    }
                }
                arrows.paint(window);
            },
        )
        .absolute()
        .inset_0()
        .into_any_element(),
    )
}

/// What goes through the link under the pointer, beside its line and over everything else.
fn link_name(model: &AppModel) -> Option<AnyElement> {
    let stage = &model.pipelines_v4.stage;
    let hovered = stage.hovered_link?;
    let link = model.pipelines_v4.inter_arrows.get(hovered)?;
    if stage.company() < 1.0 || stage.flying() {
        return None;
    }
    let curve = model
        .pipelines_v4
        .arrows_on_screen()
        .into_iter()
        .find(|arrow| arrow.index == hovered)?
        .curve;
    let [x, y] = world::curve_point(&curve, 0.5);
    let [dx, dy] = curve_direction(&curve, 0.5);
    // Under a line that runs across, beside one that goes down: a box of no size at that point,
    // that its content overflows whatever it says.
    let point = div().absolute().size(px(0.0)).flex();
    let point = if dx.abs() >= dy.abs() {
        point
            .left(px(x))
            .top(px(y + 10.0))
            .justify_center()
            .items_start()
    } else {
        point.left(px(x + 12.0)).top(px(y)).items_center()
    };
    Some(
        point
            .child(
                div()
                    .debug_selector(|| "pipelines-link-name".into())
                    .flex_shrink_0()
                    .px(px(9.0))
                    .py(px(3.0))
                    .rounded(px(8.0))
                    .card_corners()
                    .bg(theme::surface_raised())
                    .border_1()
                    .border_color(theme::mix(theme::accent(), theme::surface_raised(), 0.5))
                    .frame()
                    .shadow(theme::card_shadow())
                    .whitespace_nowrap()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text())
                    .child(link.label.clone()),
            )
            .into_any_element(),
    )
}

// ------------------------------------------------------------------ floating bars

fn floating(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .occlude()
        .rounded(px(9.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface())
        .shadow(theme::card_shadow())
}

/// One control of a floating bar.
fn tool(id: impl Into<SharedString>, selected: bool, enabled: bool) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    let selector = id.to_string();
    let look = crate::appearance::profiles::active();
    let outline = look.profile.shape.outline;
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .h(px(26.0))
        .px(px(9.0))
        .rounded(px(6.0))
        .control_corners()
        .border_1()
        .border_color(if selected {
            theme::border_strong()
        } else {
            gpui::transparent_black().into()
        })
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.5))
        .text_color(if selected {
            theme::text()
        } else {
            theme::text_muted()
        })
        .when(selected, |tool| {
            if look.is_v4() {
                tool.bg(theme::surface_hover())
                    .font_weight(FontWeight::MEDIUM)
            } else {
                tool.bg(theme::accent_soft()).font_weight(theme::strong())
            }
        })
        .when(enabled, |tool| {
            tool.tab_index(0)
                .cursor_pointer()
                .hover(|style| style.bg(theme::surface_raised()).text_color(theme::text()))
                .focus_visible(|style| style.border_color(theme::accent()))
                .control_space(9.0, 0.0, theme::accent())
        })
        .when(!enabled, |tool| {
            tool.opacity(0.45)
                .when(!look.is_v4() && outline > 1.0, |t| {
                    t.border(px(outline)).px(px((9.0 + 1.0 - outline).max(0.0)))
                })
        })
}

/// `Overview` and the pipelines and drawings that are open, the one in front marked (`R4`).
fn open_tabs(
    model: &AppModel,
    front: Option<&str>,
    cx: &mut Context<AppModel>,
) -> gpui::Stateful<gpui::Div> {
    let state = &model.pipelines_v4;
    let mut tabs = bar_group("pipelines-canvas-tabs").child(
        tool("pipelines-overview-tab", front.is_none(), true)
            .on_click(cx.listener(|model, _, _, cx| model.zoom_out_pipelines_v4(cx)))
            .child(icon(Icon::Grid, px(13.0), theme::text_muted()))
            .child("Overview"),
    );
    for id in &state.open_pipeline_tabs {
        let Some(tile) = state.tile(id) else {
            continue;
        };
        let (open, close) = (id.clone(), id.clone());
        let close_selector = format!("pipelines-close-tab:{id}");
        tabs = tabs.child(
            tool(
                format!("pipelines-open-tab:{id}"),
                front == Some(id.as_str()),
                true,
            )
            .pr(px(4.0))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.open_pipeline_in_v4(open.clone(), None, cx);
            }))
            .child(if tile.kind == GridTileKind::ArchitectureDrawing {
                icon(Icon::Pencil, px(12.0), theme::warning()).into_any_element()
            } else {
                state_mark(format!("tab-state:{id}"), state_of(tile.urgency), px(13.0))
            })
            .child(div().max_w(px(150.0)).truncate().child(tile.title.clone()))
            .child(
                div()
                    .id(SharedString::from(close_selector.clone()))
                    .debug_selector(move || close_selector.clone())
                    .size(px(17.0))
                    .rounded(px(4.0))
                    .control_corners()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|style| style.bg(theme::border_strong()))
                    .tooltip(text_tooltip("Close this tab"))
                    .on_click(cx.listener(move |model, _, _, cx| {
                        cx.stop_propagation();
                        model.close_pipeline_tab_v4(&close, cx);
                    }))
                    .child(icon(Icon::X, px(10.0), theme::text_subtle())),
            ),
        );
    }
    tabs
}

pub(crate) fn bar_group(id: &'static str) -> gpui::Stateful<gpui::Div> {
    floating(id).p(px(3.0)).flex().items_center().gap(px(2.0))
}

fn toolbar(model: &AppModel, inside: Option<&str>, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pipelines_v4;
    let read_only = model.inspected_branch.clone();
    let group = bar_group;

    let tabs = open_tabs(model, inside, cx);
    let mut bar = div()
        .absolute()
        .top(px(12.0))
        .left(px(12.0))
        .right(px(12.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(tabs);

    if let Some(tile) = inside.and_then(|id| state.tile(id)) {
        if !tile.executions.is_empty() && read_only.is_none() {
            let shown = match &state.zoom {
                PipelinesZoom::InsidePipeline { execution_id, .. } => execution_id.as_deref(),
                _ => None,
            };
            bar = bar.child(
                group("pipelines-run-tabs")
                    .child(bar_label("Runs"))
                    .children(tile.executions.iter().take(4).map(|run| {
                        let (pipeline, id) = (tile.id.clone(), run.execution_id.clone());
                        tool(
                            format!("pipelines-exec-tab:{id}"),
                            shown == Some(run.execution_id.as_str()),
                            true,
                        )
                        .px(px(7.0))
                        .tooltip(text_tooltip(format!("{} · {}", run.label, run.status_text)))
                        .on_click(cx.listener(move |model, _, _, cx| {
                            model.show_pipeline_run_v4(&pipeline, &id, cx);
                        }))
                        .child(state_mark(
                            format!("run-state:{}", run.execution_id),
                            state_of(run.urgency),
                            px(12.0),
                        ))
                        .child(run.label.clone())
                    })),
            );
        }
        if read_only.is_none() {
            if super::run_form::runs_from_canvas(tile) {
                let id = tile.id.clone();
                bar = bar.child(
                    group("pipelines-run-tools").child(
                        tool("pipelines-run", false, true)
                            .text_color(theme::accent())
                            .tooltip(text_tooltip("Say what the run is about and start it"))
                            .on_click(cx.listener(move |model, _, _, cx| {
                                model.open_run_form(&id, cx);
                            }))
                            .child(icon(Icon::Play, px(12.0), theme::accent()))
                            .child("Run"),
                    ),
                );
            }
            let id = tile.id.clone();
            bar = if tile.is_editable() {
                bar.child(
                    group("pipelines-edit-tools").child(
                        tool("pipelines-add-agent", false, true)
                            .on_click(cx.listener(move |model, _, _, cx| {
                                model.add_agent_to_v4_pipeline(&id, cx);
                            }))
                            .child("+ Agent"),
                    ),
                )
            } else {
                bar.child(
                    group("pipelines-default-note")
                        .tooltip(text_tooltip(
                            "The app runs these stages for every feature the Forge hands over",
                        ))
                        .child(bar_label("part of the app · starts from the Forge")),
                )
            };
        }
    } else if read_only.is_none() && model.workspace.read(cx).project_id.is_some() {
        let link = match &state.link_mode {
            None => "Link pipelines".to_owned(),
            Some(LinkMode::Pick) => "Click the pipeline that sends…".to_owned(),
            Some(LinkMode::From(_)) => "Click the pipeline that receives…".to_owned(),
        };
        bar = bar.child(
            group("pipelines-create-tools")
                .child(
                    tool("agents-new-pipeline", false, true)
                        .tooltip(text_tooltip("New pipeline in this project"))
                        .on_click(cx.listener(|model, _, _, cx| model.create_new_v4_pipeline(cx)))
                        .child("+ Pipeline"),
                )
                .child(
                    tool("pipelines-new-drawing", false, true)
                        .tooltip(text_tooltip("New architecture drawing in this project"))
                        .on_click(cx.listener(|model, _, _, cx| {
                            model.create_drawing_from_pipelines(cx);
                        }))
                        .child("+ Drawing"),
                )
                .child(
                    tool("pipelines-link", state.link_mode.is_some(), true)
                        .tooltip(text_tooltip(
                            "Start one pipeline when another one sends its result",
                        ))
                        .on_click(
                            cx.listener(|model, _, _, cx| model.toggle_pipeline_link_mode(cx)),
                        )
                        .child(link),
                ),
        );
    }
    if let Some(branch) = read_only {
        bar = bar.child(
            group("pipelines-readonly-branch-tag")
                .border_color(theme::mix(theme::accent(), theme::border(), 0.5))
                .child(
                    div()
                        .pl(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .text_color(theme::text_muted())
                        .child(icon(Icon::GitBranch, px(12.0), theme::accent()))
                        .child(
                            div()
                                .text_color(theme::text())
                                .font_weight(FontWeight::MEDIUM)
                                .child(branch),
                        )
                        .child("read-only"),
                )
                .child(
                    tool("pipelines-back-to-branch", false, true)
                        .text_color(theme::accent())
                        .on_click(cx.listener(|model, _, window, cx| {
                            model.dispatch_ui_command(
                                crate::shell_commands::UiCommand::InspectBranch(None),
                                "pipelines-toolbar",
                                window,
                                cx,
                            );
                        }))
                        .child("Back to the current branch"),
                ),
        );
    }
    bar.into_any_element()
}

fn bar_label(text: &'static str) -> AnyElement {
    div()
        .px(px(7.0))
        .text_size(px(12.0))
        .text_color(theme::text_subtle())
        .child(text)
        .into_any_element()
}

/// Line samples, not dots: the legend shows the strokes the canvas uses.
fn legend(inside: bool) -> AnyElement {
    let entry = |sample: AnyElement, text: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(sample)
            .child(text)
            .into_any_element()
    };
    let line = |color: gpui::Rgba, dash: bool, heads: (bool, bool)| {
        canvas(
            |_, _, _| (),
            move |area, _, window, _| {
                let y = f32::from(area.origin.y) + f32::from(area.size.height) * 0.5;
                let (left, right) = (
                    f32::from(area.origin.x),
                    f32::from(area.origin.x + area.size.width),
                );
                let curve = [[left, y], [left + 8.0, y], [right - 8.0, y], [right, y]];
                let mut sample = thumb::Lines::default();
                sample.curve(&curve, 1.8, color, dash.then_some([5.0, 4.0]));
                if heads.0 {
                    sample.arrow_head([left, y], [-1.0, 0.0], 7.0, color);
                }
                if heads.1 {
                    sample.arrow_head([right, y], [1.0, 0.0], 7.0, color);
                }
                sample.paint(window);
            },
        )
        .w(px(28.0))
        .h(px(10.0))
        .into_any_element()
    };
    let mark = |text: &'static str, ink: gpui::Rgba| badge(text, ink);
    floating("pipelines-v4-legend")
        .absolute()
        .left(px(12.0))
        .bottom(px(12.0))
        .max_w(gpui::relative(0.66))
        .px(px(10.0))
        .py(px(7.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(14.0))
        .gap_y(px(5.0))
        .text_size(px(11.5))
        .text_color(theme::text_muted())
        .children(if inside {
            vec![
                entry(
                    line(
                        if crate::appearance::profiles::active().is_v4() {
                            theme::edge()
                        } else {
                            theme::text_muted()
                        },
                        false,
                        (false, true),
                    ),
                    "artifact",
                ),
                entry(line(theme::purple(), true, (true, true)), "question"),
                entry(
                    line(theme::warning(), false, (false, true)),
                    "from another project",
                ),
                entry(mark("G", theme::success()), "guaranteed by the app"),
                entry(mark("P", theme::warning()), "only asked in the prompt"),
            ]
        } else {
            vec![
                entry(
                    line(theme::accent(), false, (false, true)),
                    "starts the next one",
                ),
                entry(line(theme::accent(), false, (true, true)), "asks and waits"),
                entry(badge("default", theme::text_muted()), "comes with the app"),
                entry(badge("yours", theme::purple()), "made by you"),
                entry(badge("drawing", theme::warning()), "architecture"),
            ]
        })
        .into_any_element()
}

fn zoom_box(
    model: &AppModel,
    placed: &[PlacedTile],
    inside: Option<&str>,
    right: f32,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let scale = inside
        .and_then(|id| placed.iter().find(|tile| tile.id == id))
        .map_or(model.pipelines_v4.stage.camera.k, |tile| {
            tile.projection.scale
        });
    let button = |id: &'static str, glyph: Icon, tip: &'static str| {
        tool(id, false, true)
            .w(px(26.0))
            .px_0()
            .justify_center()
            .tooltip(text_tooltip(tip))
            .child(icon(glyph, px(13.0), theme::text_muted()))
    };
    floating("pipelines-zoom-box")
        .absolute()
        .right(px(right))
        .bottom(px(12.0))
        .p(px(3.0))
        .flex()
        .items_center()
        .gap(px(2.0))
        .child(
            button("pipelines-zoom-out-btn", Icon::Minus, "Zoom out").on_click(cx.listener(
                |model, _, _, cx| model.zoom_pipelines_canvas(1.0 / 1.25, None, cx),
            )),
        )
        .child(
            div()
                .debug_selector(|| "pipelines-zoom-label".into())
                .w(px(42.0))
                .flex()
                .justify_center()
                .font_family(theme::code_font())
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child(format!("{}%", (scale * 100.0).round())),
        )
        .child(
            button("pipelines-zoom-in-btn", Icon::Plus, "Zoom in").on_click(cx.listener(
                |model, _, _, cx| model.zoom_pipelines_canvas(1.25, None, cx),
            )),
        )
        .child(
            button("agents-fit", Icon::Maximize, "Fit to the screen")
                .on_click(cx.listener(|model, _, _, cx| model.fit_pipelines_v4(cx))),
        )
        .child(info_tip(
            "pipelines-canvas-help",
            if inside.is_some() {
                "Drag the background or scroll to move; hold Ctrl and scroll to zoom. The pipeline has the canvas to itself: Esc brings the others back. Drag a block to arrange it; the arrangement stays on this computer."
            } else {
                "Drag the background or scroll to move; hold Ctrl and scroll to zoom. Point at a line to read what goes through it. Click a pipeline to enter it, or drag it to arrange them; the arrangement stays on this computer."
            },
        ))
        .into_any_element()
}

/// The open pipelines and drawings, over a drawing.
pub(crate) fn drawing_tabs(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let front = match &model.pipelines_v4.zoom {
        PipelinesZoom::InsideDrawing { drawing_id } => Some(drawing_id.clone()),
        _ => None,
    };
    open_tabs(model, front.as_deref(), cx).into_any_element()
}

fn drawing_editor(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    // Until the drawing is read there is nothing for its bars to float over.
    let waiting = model.canvas.active.is_none();
    div()
        .id("pipelines-v4-drawing")
        .debug_selector(|| "pipelines-v4-drawing".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .when(waiting, |page| {
            page.child(div().p(px(12.0)).flex().child(drawing_tabs(model, cx)))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .child(crate::canvas_view::canvas_panel(model, cx)),
        )
        .into_any_element()
}

impl super::PipelinesV4State {
    /// Progress of the dot that crosses a line when a turn passes (`N162`).
    pub(crate) fn handoff_progress(&self, now: Instant) -> Option<f32> {
        if motion::reduced_motion() {
            return None;
        }
        let seconds = now
            .saturating_duration_since(self.handoff_started_at?)
            .as_secs_f32();
        (seconds <= HANDOFF_SECONDS)
            .then(|| motion::ease_in_out_cubic((seconds / HANDOFF_SECONDS).clamp(0.0, 1.0)))
    }

    fn handoff_in_flight(&self, now: Instant) -> bool {
        self.handoff_progress(now).is_some()
    }

    /// Whether a block on screen pulses: an open pipeline with an agent working or waiting for
    /// the developer. The overview rests.
    pub(crate) fn has_live_canvas_motion(&self) -> bool {
        !motion::reduced_motion()
            && self
                .selected_pipeline_id()
                .and_then(|id| self.tile(id))
                .is_some_and(|tile| {
                    tile.node_runtime.values().any(|state| {
                        matches!(
                            state.urgency,
                            Some(TileUrgency::Running | TileUrgency::NeedsYou)
                        )
                    })
                })
    }
}

#[cfg(test)]
mod jump_tests {
    use super::*;
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::theme::{ThemeMode, ThemeTestGuard};
    use gpui::{Entity, Render, TestAppContext, Window};

    struct Header(Entity<AppModel>);

    impl Render for Header {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |_, cx| {
                div().group("pipeline-header").p_8().child(head_jump(
                    "pipeline-header".into(),
                    "implementation",
                    "forge",
                    Icon::Hammer,
                    "See its features in the Forge",
                    AppView::Forge,
                    cx,
                ))
            })
        }
    }

    #[gpui::test]
    fn appearance_canvas_reaches_forge_without_the_pointer(cx: &mut TestAppContext) {
        let _theme = ThemeTestGuard::new();
        profiles::set_active(Look {
            profile: &PROFILES[5],
            mode: ThemeMode::Light,
        });
        let (header, visual) = cx.add_window_view(|_, cx| Header(cx.new(AppModel::new_for_test)));
        let model = header.read_with(visual, |h, _| h.0.clone());
        visual.run_until_parked();
        assert_ne!(
            model.read_with(visual, |m, _| m.active_view()),
            AppView::Forge
        );
        let target = visual
            .debug_bounds("tile-jump-forge:implementation")
            .unwrap();
        visual.update(|window, _| window.focus_next());
        visual.run_until_parked();
        let tip = visual
            .debug_bounds("tooltip")
            .expect("the keyboard names the action");
        assert!(tip.top() >= target.bottom());
        assert_eq!(
            visual.debug_bounds("tile-jump-forge:implementation"),
            Some(target)
        );
        visual.simulate_keystrokes("enter");
        visual.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        visual.run_until_parked();
        assert_eq!(
            model.read_with(visual, |m, _| m.active_view()),
            AppView::Forge
        );
    }

    #[test]
    fn appearance_edges_distinguish_run_progress_at_full_opacity() {
        for scale in [0.6_f32, 1.0, 1.25] {
            let (lit_w, lit_a) = edge_stroke(scale, true, true, false);
            let (pending_w, pending_a) = edge_stroke(scale, true, false, false);
            assert_eq!(lit_a, 1.0, "profile lit edge must keep full opacity");
            assert_eq!(
                pending_a, 1.0,
                "profile pending edge must keep full opacity"
            );
            assert!(
                lit_w > pending_w && pending_w >= 1.0,
                "scale {scale}: lit stroke {lit_w} must be thicker than pending {pending_w}"
            );

            let (idle_a_w, idle_a) = edge_stroke(scale, false, true, false);
            let (idle_b_w, _) = edge_stroke(scale, false, false, false);
            assert_eq!(idle_a, 1.0);
            assert_eq!(idle_a_w, idle_b_w);

            // v4 preserves opacity distinction.
            let (v4_lit_w, v4_lit_a) = edge_stroke(scale, true, true, true);
            let (v4_pend_w, v4_pend_a) = edge_stroke(scale, true, false, true);
            assert_eq!(v4_lit_w, v4_pend_w);
            assert_eq!(v4_lit_a, 1.0);
            assert_eq!(v4_pend_a, 0.55);
        }
    }
}
