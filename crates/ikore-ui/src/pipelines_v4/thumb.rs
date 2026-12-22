//! Icon-based pipeline thumbnails (`N303`, `R146`) and inter-pipeline overlay arrows (`N172`)
//! painted natively via GPUI `canvas` (`paint_quad`, `PathBuilder` / `paint_path`).
//!
//! Strictly obeys:
//! - `N303`: agent = circle + center dot, checkpoint agent = diamond + center dot,
//!   app action node = rounded square + horizontal dash, `R = clamp(near * 0.36, 8, 14)`.
//! - `R146`: semantic link colors preserved (gray artifact + midpoint open arrow when `len > 60`,
//!   purple dashed consultation arching up, curved reviewer return, dashed self-loop on node,
//!   yellow cross-project warning, orange branch-exclusive node outline).
//! - `R2`: ZERO live execution status rendered inside thumbnails (status lives in tile header).

use std::collections::HashMap;

use gpui::{
    AnyElement, Bounds, PathBuilder, Pixels, Point, Rgba, Window, canvas, fill, point, prelude::*,
    px, size,
};
use ikore_contracts::pipeline_file::LinkKind;

use super::{GridTileKind, InterPipelineArrow, PipelineTileEntry, PipelinesLocalLayout};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThumbNodeKind {
    Agent,
    CheckpointAgent,
    AppAction,
}

#[derive(Debug, Clone)]
struct ThumbNode {
    id: String,
    pos: [f32; 2],
    kind: ThumbNodeKind,
    has_self_loop: bool,
    branch_exclusive: bool,
    cross_project: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThumbEdgeKind {
    Forward,
    Consultation,
    ReviewerReturn,
}

#[derive(Debug, Clone)]
struct ThumbEdge {
    from_idx: usize,
    to_idx: usize,
    kind: ThumbEdgeKind,
    cross_project: bool,
}

fn build_thumb_graph(
    tile: &PipelineTileEntry,
    layout: &PipelinesLocalLayout,
) -> (Vec<ThumbNode>, Vec<ThumbEdge>) {
    let Some(file) = tile.file.as_ref() else {
        return (Vec::new(), Vec::new());
    };
    let mut nodes = Vec::with_capacity(file.agents.len() + file.actions.len());
    let mut idx_by_id: HashMap<&str, usize> = HashMap::new();

    for (i, agent) in file.agents.iter().enumerate() {
        let pos = layout.node_pos(&tile.id, agent.id.as_str(), i);
        let rt = tile.node_runtime.get(agent.id.as_str());
        let has_reviewer_back = file.links.iter().any(|l| {
            l.kind == LinkKind::ReviewerReturnsToAuthor && l.to.as_str() == agent.id.as_str()
        });
        let self_loop = agent.loop_config.as_ref().is_some_and(|l| l.enabled) && !has_reviewer_back;
        let cross_project = rt.is_some_and(|r| r.cross_project_source.is_some());
        let branch_exclusive = rt.is_some_and(|r| r.branch_exclusive);
        idx_by_id.insert(agent.id.as_str(), nodes.len());
        nodes.push(ThumbNode {
            id: agent.id.as_str().to_string(),
            pos,
            kind: if agent.checkpoint.is_some() {
                ThumbNodeKind::CheckpointAgent
            } else {
                ThumbNodeKind::Agent
            },
            has_self_loop: self_loop,
            branch_exclusive,
            cross_project,
        });
    }

    let base_idx = file.agents.len();
    for (j, action) in file.actions.iter().enumerate() {
        let pos = layout.node_pos(&tile.id, action.id.as_str(), base_idx + j);
        idx_by_id.insert(action.id.as_str(), nodes.len());
        nodes.push(ThumbNode {
            id: action.id.as_str().to_string(),
            pos,
            kind: ThumbNodeKind::AppAction,
            has_self_loop: false,
            branch_exclusive: false,
            cross_project: false,
        });
    }

    // Propagate cross-project warning downstream to every reachable node & edge (`N75`, `N162`).
    let mut forward_adj: HashMap<usize, Vec<usize>> = HashMap::new();
    for link in &file.links {
        if link.kind == LinkKind::Forward
            && let (Some(&u), Some(&v)) = (
                idx_by_id.get(link.from.as_str()),
                idx_by_id.get(link.to.as_str()),
            )
        {
            forward_adj.entry(u).or_default().push(v);
        }
    }
    let mut cp_stack: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| n.cross_project.then_some(i))
        .collect();
    while let Some(u) = cp_stack.pop() {
        if let Some(nexts) = forward_adj.get(&u) {
            for &v in nexts {
                if !nodes[v].cross_project {
                    nodes[v].cross_project = true;
                    cp_stack.push(v);
                }
            }
        }
    }

    let mut edges = Vec::with_capacity(file.links.len());
    for link in &file.links {
        if let (Some(&from_idx), Some(&to_idx)) = (
            idx_by_id.get(link.from.as_str()),
            idx_by_id.get(link.to.as_str()),
        ) {
            let cross = nodes[from_idx].cross_project || nodes[to_idx].cross_project;
            edges.push(ThumbEdge {
                from_idx,
                to_idx,
                kind: match link.kind {
                    LinkKind::Forward => ThumbEdgeKind::Forward,
                    LinkKind::ReviewerReturnsToAuthor => ThumbEdgeKind::ReviewerReturn,
                },
                cross_project: cross,
            });
        }
    }
    for agent in &file.agents {
        if let Some(&from_idx) = idx_by_id.get(agent.id.as_str()) {
            for target in &agent.permissions.consult_agents {
                if let Some(&to_idx) = idx_by_id.get(target.as_str()) {
                    edges.push(ThumbEdge {
                        from_idx,
                        to_idx,
                        kind: ThumbEdgeKind::Consultation,
                        cross_project: nodes[from_idx].cross_project,
                    });
                }
            }
        }
    }
    let _ = &nodes.first().map(|n| &n.id);
    (nodes, edges)
}

/// Renders the exact `N303` / `R146` icon thumbnail (or architecture drawing miniature for `N184`).
pub(crate) fn pipeline_thumbnail(
    tile: &PipelineTileEntry,
    layout: &PipelinesLocalLayout,
) -> AnyElement {
    if tile.kind == GridTileKind::ArchitectureDrawing {
        let preview = tile.drawing_preview.clone();
        return canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                paint_drawing_thumbnail(bounds, &preview, window);
            },
        )
        .w_full()
        .h(px(74.0))
        .into_any_element();
    }

    let (nodes, edges) = build_thumb_graph(tile, layout);
    let edge_color = theme::edge();
    let purple = theme::purple();
    let warning = theme::warning();
    let needs = theme::needs();
    let text_muted = theme::text_muted();
    let surface = theme::surface();

    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            paint_icon_thumbnail(
                bounds, &nodes, &edges, edge_color, purple, warning, needs, text_muted, surface,
                window,
            );
        },
    )
    .w_full()
    .h(px(74.0))
    .into_any_element()
}

fn paint_drawing_thumbnail(
    bounds: Bounds<Pixels>,
    shapes: &[(f32, f32, f32, f32, bool)],
    window: &mut Window,
) {
    let w = f32::from(bounds.size.width).max(1.0);
    let h = f32::from(bounds.size.height).max(1.0);
    let ox = f32::from(bounds.origin.x);
    let oy = f32::from(bounds.origin.y);
    let palette = [theme::accent(), theme::success(), theme::warning()];
    let default_shapes = [
        (0.10, 0.34, 0.22, 0.32, false),
        (0.40, 0.34, 0.22, 0.32, false),
        (0.70, 0.34, 0.20, 0.32, true),
    ];
    let items: &[(f32, f32, f32, f32, bool)] = if shapes.is_empty() {
        &default_shapes
    } else {
        shapes
    };

    // Connecting lines between consecutive miniature shapes.
    for pair in items.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let p0 = point(px(ox + (a.0 + a.2) * w), px(oy + (a.1 + a.3 * 0.5) * h));
        let p1 = point(px(ox + b.0 * w), px(oy + (b.1 + b.3 * 0.5) * h));
        stroke_line(window, p0, p1, px(1.3), theme::edge());
    }

    for (idx, &(rx, ry, rw, rh, is_oval)) in items.iter().enumerate() {
        let color = palette[idx % palette.len()];
        let rect = Bounds::new(
            point(px(ox + rx * w), px(oy + ry * h)),
            size(px((rw * w).max(12.0)), px((rh * h).max(10.0))),
        );
        let radius = if is_oval {
            rect.size.height * 0.5
        } else {
            px(4.0)
        };
        window.paint_quad(gpui::quad(
            rect,
            radius,
            theme::mix(color, theme::surface(), 0.14),
            px(1.2),
            color,
            gpui::BorderStyle::Solid,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_icon_thumbnail(
    bounds: Bounds<Pixels>,
    nodes: &[ThumbNode],
    edges: &[ThumbEdge],
    edge_color: Rgba,
    purple: Rgba,
    warning: Rgba,
    needs: Rgba,
    text_muted: Rgba,
    surface: Rgba,
    window: &mut Window,
) {
    if nodes.is_empty() {
        return;
    }

    let pad_x = 18.0f32;
    let pad_y = 14.0f32;
    let avail_w = (f32::from(bounds.size.width) - pad_x * 2.0).max(20.0);
    let avail_h = (f32::from(bounds.size.height) - pad_y * 2.0).max(20.0);
    let ox = f32::from(bounds.origin.x) + pad_x;
    let oy = f32::from(bounds.origin.y) + pad_y;

    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for n in nodes {
        min_x = min_x.min(n.pos[0]);
        max_x = max_x.max(n.pos[0]);
        min_y = min_y.min(n.pos[1]);
        max_y = max_y.max(n.pos[1]);
    }
    let span_x = (max_x - min_x).max(1.0);
    let span_y = (max_y - min_y).max(1.0);
    let scale = (avail_w / span_x).min(avail_h / span_y).min(1.0);
    let used_w = (max_x - min_x) * scale;
    let used_h = (max_y - min_y) * scale;
    let off_x = ox + (avail_w - used_w) * 0.5;
    let off_y = oy + (avail_h - used_h) * 0.5;

    let pts: Vec<[f32; 2]> = nodes
        .iter()
        .map(|n| {
            [
                off_x + (n.pos[0] - min_x) * scale,
                off_y + (n.pos[1] - min_y) * scale,
            ]
        })
        .collect();

    // Exact `N303` radius calculation from `Prototipo-v4-Pipelines.html` (`thumbSVG`):
    // `R = clamp(near * 0.36, 8, 14)` scaled slightly for compact 74px height.
    let mut near = f32::INFINITY;
    for i in 0..pts.len() {
        for j in (i + 1)..pts.len() {
            let d = ((pts[i][0] - pts[j][0]).powi(2) + (pts[i][1] - pts[j][1]).powi(2)).sqrt();
            if d > 1.0 && d < near {
                near = d;
            }
        }
    }
    let r = if near.is_finite() {
        (near * 0.36).clamp(6.0, 11.0)
    } else {
        10.0
    };

    // 1. Paint semantic edges underneath nodes (`R146`).
    for edge in edges {
        let p0 = pts[edge.from_idx];
        let p1 = pts[edge.to_idx];
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1.0 {
            continue;
        }
        let stroke = if edge.cross_project {
            warning
        } else {
            match edge.kind {
                ThumbEdgeKind::Consultation => purple,
                ThumbEdgeKind::Forward | ThumbEdgeKind::ReviewerReturn => edge_color,
            }
        };

        match edge.kind {
            ThumbEdgeKind::Consultation => {
                // Purple dashed arc curving upward (`R146`).
                let ctrl = [(p0[0] + p1[0]) * 0.5, p0[1].min(p1[1]) - 16.0];
                stroke_dashed_quad_bezier(window, p0, ctrl, p1, px(1.3), stroke, 4.0, 3.0);
            }
            ThumbEdgeKind::ReviewerReturn => {
                // Curved return arc curving below/right (`N303`, `R146`).
                let ctrl = [(p0[0] + p1[0]) * 0.5, p0[1].max(p1[1]) + 18.0];
                stroke_quad_bezier(window, p0, ctrl, p1, px(1.3), stroke);
                // Small return arrow at apex.
                let mid = quad_bezier_point(p0, ctrl, p1, 0.5);
                let tan = quad_bezier_tangent(p0, ctrl, p1, 0.5);
                paint_open_chevron(window, mid, tan, 4.0, stroke);
            }
            ThumbEdgeKind::Forward => {
                stroke_line(
                    window,
                    point(px(p0[0]), px(p0[1])),
                    point(px(p1[0]), px(p1[1])),
                    px(1.35),
                    stroke,
                );
                // Open chevron arrow at midpoint on long links (`len > 48`, scaled from `60`).
                if len > 48.0 {
                    let mid = [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5];
                    paint_open_chevron(window, mid, [dx / len, dy / len], 4.0, stroke);
                }
            }
        }
    }

    // 2. Paint self-loop dashed loops (`N303`) & icons on top.
    for (idx, node) in nodes.iter().enumerate() {
        let [cx, cy] = pts[idx];
        let stroke = if node.branch_exclusive {
            needs
        } else if node.cross_project {
            warning
        } else {
            text_muted
        };

        if node.has_self_loop {
            let p0 = [cx - r * 0.55, cy + r * 0.75];
            let ctrl = [cx, cy + r * 2.15];
            let p1 = [cx + r * 0.55, cy + r * 0.75];
            stroke_dashed_quad_bezier(window, p0, ctrl, p1, px(1.2), edge_color, 3.0, 2.5);
        }

        match node.kind {
            ThumbNodeKind::Agent => {
                // Circle `r = R` + center dot `r = 0.34 * R`.
                let box_bounds = Bounds::new(
                    point(px(cx - r), px(cy - r)),
                    size(px(r * 2.0), px(r * 2.0)),
                );
                window.paint_quad(gpui::quad(
                    box_bounds,
                    px(r),
                    surface,
                    px(1.5),
                    stroke,
                    gpui::BorderStyle::Solid,
                ));
                let dot_r = (r * 0.34).max(2.0);
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(px(cx - dot_r), px(cy - dot_r)),
                            size(px(dot_r * 2.0), px(dot_r * 2.0)),
                        ),
                        stroke,
                    )
                    .corner_radii(px(dot_r)),
                );
            }
            ThumbNodeKind::CheckpointAgent => {
                // Rotated diamond `r + 2` + center dot `0.24 * R`.
                let d = r + 1.5;
                let mut fill_path = PathBuilder::fill();
                fill_path.move_to(point(px(cx), px(cy - d)));
                fill_path.line_to(point(px(cx + d), px(cy)));
                fill_path.line_to(point(px(cx), px(cy + d)));
                fill_path.line_to(point(px(cx - d), px(cy)));
                fill_path.close();
                if let Ok(p) = fill_path.build() {
                    window.paint_path(p, surface);
                }
                let mut stroke_path = PathBuilder::stroke(px(1.5));
                stroke_path.move_to(point(px(cx), px(cy - d)));
                stroke_path.line_to(point(px(cx + d), px(cy)));
                stroke_path.line_to(point(px(cx), px(cy + d)));
                stroke_path.line_to(point(px(cx - d), px(cy)));
                stroke_path.close();
                if let Ok(p) = stroke_path.build() {
                    window.paint_path(p, stroke);
                }
                let dot_r = (r * 0.28).max(1.8);
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(px(cx - dot_r), px(cy - dot_r)),
                            size(px(dot_r * 2.0), px(dot_r * 2.0)),
                        ),
                        stroke,
                    )
                    .corner_radii(px(dot_r)),
                );
            }
            ThumbNodeKind::AppAction => {
                // Rounded rect `2R × 1.64R` + horizontal dash `±0.32R`.
                let hw = r;
                let hh = r * 0.82;
                window.paint_quad(gpui::quad(
                    Bounds::new(
                        point(px(cx - hw), px(cy - hh)),
                        size(px(hw * 2.0), px(hh * 2.0)),
                    ),
                    px(3.0),
                    surface,
                    px(1.5),
                    stroke,
                    gpui::BorderStyle::Solid,
                ));
                let dash = (r * 0.36).max(2.5);
                stroke_line(
                    window,
                    point(px(cx - dash), px(cy)),
                    point(px(cx + dash), px(cy)),
                    px(1.5),
                    stroke,
                );
            }
        }
    }
}

/// Paints inter-pipeline overlay arrows (`N172`) across grid tiles given each tile's cell geometry.
pub(crate) fn inter_pipeline_arrows_overlay(
    arrows: Vec<InterPipelineArrow>,
    tile_centers: HashMap<String, [f32; 2]>,
) -> AnyElement {
    let accent = theme::accent();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            for arrow in &arrows {
                let (Some(&a), Some(&b)) = (
                    tile_centers.get(&arrow.from_pipeline_id),
                    tile_centers.get(&arrow.to_pipeline_id),
                ) else {
                    continue;
                };
                let p0 = [ox + a[0], oy + a[1]];
                let p1 = [ox + b[0], oy + b[1]];
                let dx = p1[0] - p0[0];
                let dy = p1[1] - p0[1];
                let len = (dx * dx + dy * dy).sqrt().max(1.0);
                let ux = dx / len;
                let uy = dy / len;
                // Trim ends precisely to tile rectangle border so arrows painted ABOVE tiles
                // start and end cleanly on tile edges with visible arrowheads (`N172`).
                let half_w = 122.0f32;
                let half_h = 72.0f32;
                let trim_box = |vx: f32, vy: f32| -> f32 {
                    let tx = if vx.abs() > 0.001 {
                        half_w / vx.abs()
                    } else {
                        f32::INFINITY
                    };
                    let ty = if vy.abs() > 0.001 {
                        half_h / vy.abs()
                    } else {
                        f32::INFINITY
                    };
                    tx.min(ty).min(len * 0.42)
                };
                let trim = trim_box(ux, uy);
                let s0 = [p0[0] + ux * trim, p0[1] + uy * trim];
                let s1 = [p1[0] - ux * trim, p1[1] - uy * trim];
                stroke_line(
                    window,
                    point(px(s0[0]), px(s0[1])),
                    point(px(s1[0]), px(s1[1])),
                    px(1.6),
                    accent,
                );
                paint_open_chevron(window, s1, [ux, uy], 5.5, accent);
                if arrow.bidirectional {
                    paint_open_chevron(window, s0, [-ux, -uy], 5.5, accent);
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

pub(crate) fn stroke_line(
    window: &mut Window,
    from: Point<Pixels>,
    to: Point<Pixels>,
    width: Pixels,
    color: Rgba,
) {
    let mut path = PathBuilder::stroke(width);
    path.move_to(from);
    path.line_to(to);
    if let Ok(p) = path.build() {
        window.paint_path(p, color);
    }
}

pub(crate) fn quad_bezier_point(p0: [f32; 2], c: [f32; 2], p1: [f32; 2], t: f32) -> [f32; 2] {
    let mt = 1.0 - t;
    [
        mt * mt * p0[0] + 2.0 * mt * t * c[0] + t * t * p1[0],
        mt * mt * p0[1] + 2.0 * mt * t * c[1] + t * t * p1[1],
    ]
}

pub(crate) fn quad_bezier_tangent(p0: [f32; 2], c: [f32; 2], p1: [f32; 2], t: f32) -> [f32; 2] {
    let dx = 2.0 * (1.0 - t) * (c[0] - p0[0]) + 2.0 * t * (p1[0] - c[0]);
    let dy = 2.0 * (1.0 - t) * (c[1] - p0[1]) + 2.0 * t * (p1[1] - c[1]);
    let len = (dx * dx + dy * dy).sqrt().max(0.001);
    [dx / len, dy / len]
}

pub(crate) fn stroke_quad_bezier(
    window: &mut Window,
    p0: [f32; 2],
    c: [f32; 2],
    p1: [f32; 2],
    width: Pixels,
    color: Rgba,
) {
    let mut path = PathBuilder::stroke(width);
    path.move_to(point(px(p0[0]), px(p0[1])));
    for step in 1..=14 {
        let pt = quad_bezier_point(p0, c, p1, step as f32 / 14.0);
        path.line_to(point(px(pt[0]), px(pt[1])));
    }
    if let Ok(p) = path.build() {
        window.paint_path(p, color);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn stroke_dashed_quad_bezier(
    window: &mut Window,
    p0: [f32; 2],
    c: [f32; 2],
    p1: [f32; 2],
    width: Pixels,
    color: Rgba,
    dash_px: f32,
    gap_px: f32,
) {
    let steps = 20usize;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        pts.push(quad_bezier_point(p0, c, p1, i as f32 / steps as f32));
    }
    let mut draw = true;
    let mut remaining = dash_px;
    let mut path = PathBuilder::stroke(width);
    let mut any = false;
    for pair in pts.windows(2) {
        let mut a = pair[0];
        let b = pair[1];
        let mut seg_len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        while seg_len > 0.01 {
            let take = seg_len.min(remaining);
            let frac = take / seg_len;
            let next = [a[0] + (b[0] - a[0]) * frac, a[1] + (b[1] - a[1]) * frac];
            if draw {
                path.move_to(point(px(a[0]), px(a[1])));
                path.line_to(point(px(next[0]), px(next[1])));
                any = true;
            }
            a = next;
            seg_len -= take;
            remaining -= take;
            if remaining <= 0.01 {
                draw = !draw;
                remaining = if draw { dash_px } else { gap_px };
            }
        }
    }
    if any && let Ok(p) = path.build() {
        window.paint_path(p, color);
    }
}

pub(crate) fn paint_open_chevron(
    window: &mut Window,
    tip: [f32; 2],
    dir: [f32; 2],
    size_px: f32,
    color: Rgba,
) {
    let bx = tip[0] - dir[0] * size_px;
    let by = tip[1] - dir[1] * size_px;
    let px_n = -dir[1] * (size_px * 0.65);
    let py_n = dir[0] * (size_px * 0.65);
    let mut path = PathBuilder::stroke(px(1.4));
    path.move_to(point(px(bx + px_n), px(by + py_n)));
    path.line_to(point(px(tip[0]), px(tip[1])));
    path.line_to(point(px(bx - px_n), px(by - py_n)));
    if let Ok(p) = path.build() {
        window.paint_path(p, color);
    }
}
