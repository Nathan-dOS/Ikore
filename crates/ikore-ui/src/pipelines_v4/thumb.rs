//! Painting of the canvas lines and icon thumbnails (`N303`, `R146`): curves, arrow heads, the
//! dot grid, the thumbnail of a pipeline and the miniature of a drawing. A thumbnail shows the
//! shape of the work and never its state (`R2`); the state is in the tile's header.

use gpui::{
    BorderStyle, Bounds, PathBuilder, Pixels, Point, Rgba, Window, fill, point, px, quad, size,
};
use ikore_core::companion_drawings::{
    CanvasElementKindV1, CanvasElementV1, CanvasSceneV1, CanvasSemanticColor, CanvasStrokeStyle,
    geometry::{connector_world_points, paint_order},
};

use super::world::{
    Curve, EdgeKind, GraphNode, NodeShape, Point2, Projection, Rect, Thumbnail, curve_direction,
    curve_point, map_curve,
};
use crate::theme;

/// `color` seen through `alpha`.
pub(crate) fn faded(color: Rgba, alpha: f32) -> Rgba {
    Rgba {
        a: color.a * alpha,
        ..color
    }
}

fn at(p: Point2) -> Point<Pixels> {
    point(px(p[0]), px(p[1]))
}

pub(crate) fn stroke_curve(
    window: &mut Window,
    curve: &Curve,
    width: f32,
    color: Rgba,
    dash: Option<[f32; 2]>,
) {
    let mut path = PathBuilder::stroke(px(width));
    if let Some([on, off]) = dash {
        path = path.dash_array(&[px(on), px(off)]);
    }
    path.move_to(at(curve[0]));
    path.cubic_bezier_to(at(curve[3]), at(curve[1]), at(curve[2]));
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn stroke_polyline(window: &mut Window, points: &[Point2], closed: bool, width: f32, color: Rgba) {
    let mut path = PathBuilder::stroke(px(width));
    let mut points = points.iter().copied();
    let Some(first) = points.next() else {
        return;
    };
    path.move_to(at(first));
    for next in points {
        path.line_to(at(next));
    }
    if closed {
        path.close();
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn fill_polygon(window: &mut Window, points: &[Point2], color: Rgba) {
    let mut path = PathBuilder::fill();
    let mut points = points.iter().copied();
    let Some(first) = points.next() else {
        return;
    };
    path.move_to(at(first));
    for next in points {
        path.line_to(at(next));
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A solid arrow head whose tip is `tip`, pointing along `direction`.
pub(crate) fn arrow_head(
    window: &mut Window,
    tip: Point2,
    direction: Point2,
    length: f32,
    color: Rgba,
) {
    let [dx, dy] = direction;
    let base = [tip[0] - dx * length, tip[1] - dy * length];
    let half = length * 0.45;
    fill_polygon(
        window,
        &[
            tip,
            [base[0] - dy * half, base[1] + dx * half],
            [base[0] + dy * half, base[1] - dx * half],
        ],
        color,
    );
}

/// An open arrow head, the mark on the long links of a thumbnail (`N303`).
fn open_head(
    window: &mut Window,
    tip: Point2,
    direction: Point2,
    length: f32,
    width: f32,
    color: Rgba,
) {
    let [dx, dy] = direction;
    let base = [tip[0] - dx * length, tip[1] - dy * length];
    let half = length * 0.6;
    stroke_polyline(
        window,
        &[
            [base[0] - dy * half, base[1] + dx * half],
            tip,
            [base[0] + dy * half, base[1] - dx * half],
        ],
        false,
        width,
        color,
    );
}

/// The dot grid that travels with the camera (`N160`).
pub(crate) fn paint_grid(window: &mut Window, area: Bounds<Pixels>, camera: super::world::Camera) {
    let mut step = 5.0 * camera.k;
    while step < 17.0 {
        step *= 2.0;
    }
    while step > 40.0 {
        step *= 0.5;
    }
    let (left, top) = (f32::from(area.origin.x), f32::from(area.origin.y));
    let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
    let color = theme::grid();
    let mut x = camera.x.rem_euclid(step);
    while x < width {
        let mut y = camera.y.rem_euclid(step);
        while y < height {
            window.paint_quad(fill(
                Bounds::new(point(px(left + x), px(top + y)), size(px(1.5), px(1.5))),
                color,
            ));
            y += step;
        }
        x += step;
    }
}

fn ink(node: &GraphNode) -> Rgba {
    if node.branch_only {
        theme::needs()
    } else if node.cross_project {
        theme::warning()
    } else {
        theme::text()
    }
}

/// The icon thumbnail of a pipeline. `tile` is the tile on screen in window coordinates, `k`
/// the camera zoom.
pub(crate) fn paint_thumbnail(
    window: &mut Window,
    tile: Point2,
    k: f32,
    thumbnail: &Thumbnail,
    nodes: &[GraphNode],
    alpha: f32,
) {
    let place = |p: Point2| [tile[0] + p[0] * k, tile[1] + p[1] * k];
    let line = (1.9 * k).clamp(1.0, 2.2);
    let radius = (thumbnail.radius * k).max(4.2);
    for edge in &thumbnail.edges {
        let curve = map_curve(edge.curve, place);
        let color = faded(
            match edge.kind {
                EdgeKind::Consultation => theme::purple(),
                _ if edge.cross_project => theme::warning(),
                _ => theme::text_muted(),
            },
            alpha,
        );
        let dash = (edge.kind == EdgeKind::Consultation).then_some([3.0, 2.6]);
        stroke_curve(window, &curve, line, color, dash);
        if edge.arrow {
            open_head(
                window,
                curve_point(&curve, 0.5),
                curve_direction(&curve, 0.5),
                (6.5 * k).max(3.6),
                line,
                color,
            );
        }
    }
    let paper = faded(theme::surface(), alpha);
    for (node, center) in nodes.iter().zip(&thumbnail.centers) {
        let [x, y] = place(*center);
        let ink = faded(ink(node), alpha);
        if node.self_loop {
            // The dashed handle under an agent that may repeat its own work.
            let handle = [
                [x - radius * 0.7, y + radius * 0.5],
                [x - radius * 1.1, y + radius * 2.5],
                [x + radius * 1.1, y + radius * 2.5],
                [x + radius * 0.7, y + radius * 0.5],
            ];
            stroke_curve(
                window,
                &handle,
                line * 0.9,
                faded(theme::text_muted(), alpha),
                Some([3.0, 2.0]),
            );
        }
        match node.shape {
            NodeShape::Agent => {
                disc(window, [x, y], radius, paper, line * 1.05, ink);
                disc(window, [x, y], radius * 0.34, ink, 0.0, ink);
            }
            NodeShape::Checkpoint => {
                let d = radius + 1.4;
                let diamond = [[x, y - d], [x + d, y], [x, y + d], [x - d, y]];
                fill_polygon(window, &diamond, paper);
                stroke_polyline(window, &diamond, true, line * 1.05, ink);
                disc(window, [x, y], radius * 0.26, ink, 0.0, ink);
            }
            NodeShape::Action => {
                let (w, h) = (radius, radius * 0.82);
                window.paint_quad(quad(
                    Bounds::new(at([x - w, y - h]), size(px(w * 2.0), px(h * 2.0))),
                    px(radius * 0.24),
                    paper,
                    px(line * 1.05),
                    ink,
                    BorderStyle::Solid,
                ));
                stroke_polyline(
                    window,
                    &[[x - radius * 0.34, y], [x + radius * 0.34, y]],
                    false,
                    line * 1.05,
                    ink,
                );
            }
        }
    }
}

fn disc(window: &mut Window, center: Point2, radius: f32, fill: Rgba, border: f32, ink: Rgba) {
    window.paint_quad(quad(
        Bounds::new(
            at([center[0] - radius, center[1] - radius]),
            size(px(radius * 2.0), px(radius * 2.0)),
        ),
        px(radius),
        fill,
        px(border),
        ink,
        BorderStyle::Solid,
    ));
}

/// The real shapes and arrows of an architecture drawing, small and without their text.
pub(crate) fn paint_drawing(
    window: &mut Window,
    origin: Point2,
    projection: Projection,
    scene: &CanvasSceneV1,
) {
    let place = |p: Point2| {
        let [x, y] = projection.point(p);
        [origin[0] + x, origin[1] + y]
    };
    let background = if theme::is_dark() {
        ikore_core::companion_drawings::CanvasBackgroundMode::Dark
    } else {
        ikore_core::companion_drawings::CanvasBackgroundMode::Light
    };
    for element in paint_order(scene) {
        let color = match element.stroke_color {
            CanvasSemanticColor::Neutral => theme::text_muted(),
            other => gpui::rgb(other.rgb(background)),
        };
        if let Some([from, to]) = connector_world_points(element) {
            let (from, to) = (place(from), place(to));
            stroke_polyline(window, &[from, to], false, 1.2, color);
            if matches!(element.shape, CanvasElementKindV1::Arrow { .. }) {
                let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
                let length = dx.hypot(dy).max(0.001);
                arrow_head(window, to, [dx / length, dy / length], 5.0, color);
            }
            continue;
        }
        paint_shape(window, element, &place, color);
    }
}

fn paint_shape(
    window: &mut Window,
    element: &CanvasElementV1,
    place: &impl Fn(Point2) -> Point2,
    color: Rgba,
) {
    let [x, y] = place([element.x, element.y]);
    let [right, bottom] = place([element.x + element.width, element.y + element.height]);
    let rect = Rect::new(x, y, right - x, bottom - y);
    let dashed = element.stroke_style != CanvasStrokeStyle::Solid;
    let tint = if dashed {
        faded(color, 0.0)
    } else {
        faded(color, 0.08)
    };
    let radius = match element.shape {
        CanvasElementKindV1::Ellipse => rect.w.min(rect.h) * 0.5,
        CanvasElementKindV1::Rectangle { .. } => 4.0,
        CanvasElementKindV1::Diamond => {
            let [cx, cy] = rect.center();
            let points = [
                [cx, rect.y],
                [rect.right(), cy],
                [cx, rect.bottom()],
                [rect.x, cy],
            ];
            fill_polygon(window, &points, tint);
            stroke_polyline(window, &points, true, 1.2, color);
            return;
        }
        // The text of a drawing is not readable this small: a quiet line stands for it.
        _ => {
            let [_, cy] = rect.center();
            stroke_polyline(
                window,
                &[[rect.x, cy], [rect.right(), cy]],
                false,
                1.6,
                faded(theme::text_subtle(), 0.5),
            );
            return;
        }
    };
    window.paint_quad(quad(
        Bounds::new(at([rect.x, rect.y]), size(px(rect.w), px(rect.h))),
        px(radius),
        tint,
        px(1.2),
        color,
        if dashed {
            BorderStyle::Dashed
        } else {
            BorderStyle::Solid
        },
    ));
}
