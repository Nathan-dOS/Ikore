//! Painting of the canvas lines and icon thumbnails (`N303`, `R146`): curves, arrow heads, the
//! dot grid, the thumbnail of a pipeline and the miniature of a drawing. A thumbnail shows the
//! shape of the work and never its state (`R2`); the state is in the tile's header.

use gpui::{
    BorderStyle, Bounds, FillOptions, PathBuilder, PathStyle, Pixels, Point, Rgba, Window, fill,
    point, px, quad, size,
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

type Dash = Option<[f32; 2]>;

/// The lines of one layer of the canvas, gathered by colour and width. The renderer pays for
/// every path it paints, however short, and pays again when shapes come between two of them:
/// a layer paints all its lines first, then its shapes.
#[derive(Default)]
pub(crate) struct Lines {
    fills: Vec<(Rgba, PathBuilder)>,
    strokes: Vec<(Rgba, f32, Dash, PathBuilder)>,
}

impl Lines {
    fn stroke(&mut self, width: f32, color: Rgba, dash: Dash) -> &mut PathBuilder {
        let known = self
            .strokes
            .iter()
            .position(|(ink, wide, dashes, _)| *ink == color && *wide == width && *dashes == dash);
        let index = known.unwrap_or_else(|| {
            let mut path = PathBuilder::stroke(px(width));
            if let Some([on, off]) = dash {
                path = path.dash_array(&[px(on), px(off)]);
            }
            self.strokes.push((color, width, dash, path));
            self.strokes.len() - 1
        });
        &mut self.strokes[index].3
    }

    pub(crate) fn curve(&mut self, curve: &Curve, width: f32, color: Rgba, dash: Dash) {
        let path = self.stroke(width, color, dash);
        path.move_to(at(curve[0]));
        path.cubic_bezier_to(at(curve[3]), at(curve[1]), at(curve[2]));
    }

    pub(crate) fn polyline(&mut self, points: &[Point2], closed: bool, width: f32, color: Rgba) {
        let Some((first, rest)) = points.split_first() else {
            return;
        };
        let path = self.stroke(width, color, None);
        path.move_to(at(*first));
        for next in rest {
            path.line_to(at(*next));
        }
        if closed {
            path.close();
        }
    }

    pub(crate) fn polygon(&mut self, points: &[Point2], color: Rgba) {
        let Some((first, rest)) = points.split_first() else {
            return;
        };
        let known = self.fills.iter().position(|(ink, _)| *ink == color);
        let index = known.unwrap_or_else(|| {
            // Heads that meet on the same tip add up instead of cutting holes in each other.
            let filled = PathStyle::Fill(FillOptions::non_zero());
            self.fills
                .push((color, PathBuilder::fill().with_style(filled)));
            self.fills.len() - 1
        });
        let path = &mut self.fills[index].1;
        path.move_to(at(*first));
        for next in rest {
            path.line_to(at(*next));
        }
        path.close();
    }

    /// A solid arrow head whose tip is `tip`, pointing along `direction`.
    pub(crate) fn arrow_head(&mut self, tip: Point2, direction: Point2, length: f32, color: Rgba) {
        let [dx, dy] = direction;
        let base = [tip[0] - dx * length, tip[1] - dy * length];
        let half = length * 0.45;
        // Always the same way round: the fill counts on it.
        self.polygon(
            &[
                tip,
                [base[0] - dy * half, base[1] + dx * half],
                [base[0] + dy * half, base[1] - dx * half],
            ],
            color,
        );
    }

    /// An open arrow head, the mark on the long links of a thumbnail (`N303`).
    fn open_head(&mut self, tip: Point2, direction: Point2, length: f32, width: f32, color: Rgba) {
        let [dx, dy] = direction;
        let base = [tip[0] - dx * length, tip[1] - dy * length];
        let half = length * 0.6;
        self.polyline(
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

    pub(crate) fn paint(self, window: &mut Window) {
        for (color, path) in self.fills {
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
        for (color, _, _, path) in self.strokes {
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
    }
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
    // One layer: the dots never overlap, so nobody has to work out their order.
    window.paint_layer(area, |window| {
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
    });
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

/// The links of a thumbnail: they go under every icon.
pub(crate) fn thumbnail_links(
    lines: &mut Lines,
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
        lines.curve(&curve, line, color, dash);
        if edge.arrow {
            lines.open_head(
                curve_point(&curve, 0.5),
                curve_direction(&curve, 0.5),
                (6.5 * k).max(3.6),
                line,
                color,
            );
        }
    }
    for (node, center) in nodes.iter().zip(&thumbnail.centers) {
        if node.self_loop {
            // The dashed handle under an agent that may repeat its own work.
            let [x, y] = place(*center);
            let handle = [
                [x - radius * 0.7, y + radius * 0.5],
                [x - radius * 1.1, y + radius * 2.5],
                [x + radius * 1.1, y + radius * 2.5],
                [x + radius * 0.7, y + radius * 0.5],
            ];
            let color = faded(theme::text_muted(), alpha);
            lines.curve(&handle, line * 0.9, color, Some([3.0, 2.0]));
        }
    }
}

/// The outline of the checkpoints of a thumbnail (`N303`), over its links.
pub(crate) fn thumbnail_outlines(
    lines: &mut Lines,
    tile: Point2,
    k: f32,
    thumbnail: &Thumbnail,
    nodes: &[GraphNode],
    alpha: f32,
) {
    let line = (1.9 * k).clamp(1.0, 2.2);
    let d = (thumbnail.radius * k).max(4.2) + 1.4;
    let checkpoints = nodes
        .iter()
        .zip(&thumbnail.centers)
        .filter(|(node, _)| node.shape == NodeShape::Checkpoint);
    for (node, center) in checkpoints {
        let [x, y] = [tile[0] + center[0] * k, tile[1] + center[1] * k];
        let diamond = [[x, y - d], [x + d, y], [x, y + d], [x - d, y]];
        lines.polygon(&diamond, faded(theme::surface(), alpha));
        lines.polyline(&diamond, true, line * 1.05, faded(ink(node), alpha));
    }
}

/// The icons of a thumbnail, over all its lines.
pub(crate) fn thumbnail_icons(
    window: &mut Window,
    tile: Point2,
    k: f32,
    thumbnail: &Thumbnail,
    nodes: &[GraphNode],
    alpha: f32,
) {
    let line = (1.9 * k).clamp(1.0, 2.2);
    let radius = (thumbnail.radius * k).max(4.2);
    let paper = faded(theme::surface(), alpha);
    for (node, center) in nodes.iter().zip(&thumbnail.centers) {
        let [x, y] = [tile[0] + center[0] * k, tile[1] + center[1] * k];
        let ink = faded(ink(node), alpha);
        match node.shape {
            NodeShape::Agent => {
                disc(window, [x, y], radius, paper, line * 1.05, ink);
                disc(window, [x, y], radius * 0.34, ink, 0.0, ink);
            }
            NodeShape::Checkpoint => disc(window, [x, y], radius * 0.26, ink, 0.0, ink),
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
                bar(window, [x, y], radius * 0.68, line * 1.05, ink);
            }
        }
    }
}

/// A short level line, as a shape: it goes over other shapes.
fn bar(window: &mut Window, center: Point2, length: f32, width: f32, ink: Rgba) {
    window.paint_quad(fill(
        Bounds::new(
            at([center[0] - length * 0.5, center[1] - width * 0.5]),
            size(px(length), px(width)),
        ),
        ink,
    ));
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

/// The arrows and diamonds of an architecture drawing, small.
pub(crate) fn drawing_lines(
    lines: &mut Lines,
    origin: Point2,
    projection: Projection,
    scene: &CanvasSceneV1,
) {
    let place = |p: Point2| {
        let [x, y] = projection.point(p);
        [origin[0] + x, origin[1] + y]
    };
    for element in paint_order(scene) {
        let color = drawing_ink(element);
        if let Some([from, to]) = connector_world_points(element) {
            let (from, to) = (place(from), place(to));
            lines.polyline(&[from, to], false, 1.2, color);
            if matches!(element.shape, CanvasElementKindV1::Arrow { .. }) {
                let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
                let length = dx.hypot(dy).max(0.001);
                lines.arrow_head(to, [dx / length, dy / length], 5.0, color);
            }
        } else if matches!(element.shape, CanvasElementKindV1::Diamond) {
            let rect = drawing_rect(element, &place);
            let [cx, cy] = rect.center();
            let points = [
                [cx, rect.y],
                [rect.right(), cy],
                [cx, rect.bottom()],
                [rect.x, cy],
            ];
            lines.polygon(&points, faded(color, 0.08));
            lines.polyline(&points, true, 1.2, color);
        }
    }
}

fn drawing_ink(element: &CanvasElementV1) -> Rgba {
    let background = if theme::is_dark() {
        ikore_core::companion_drawings::CanvasBackgroundMode::Dark
    } else {
        ikore_core::companion_drawings::CanvasBackgroundMode::Light
    };
    match element.stroke_color {
        CanvasSemanticColor::Neutral => theme::text_muted(),
        other => gpui::rgb(other.rgb(background)),
    }
}

fn drawing_rect(element: &CanvasElementV1, place: &impl Fn(Point2) -> Point2) -> Rect {
    let [x, y] = place([element.x, element.y]);
    let [right, bottom] = place([element.x + element.width, element.y + element.height]);
    Rect::new(x, y, right - x, bottom - y)
}

/// The boxes and ellipses of an architecture drawing, small and without their text.
pub(crate) fn drawing_shapes(
    window: &mut Window,
    origin: Point2,
    projection: Projection,
    scene: &CanvasSceneV1,
) {
    let place = |p: Point2| {
        let [x, y] = projection.point(p);
        [origin[0] + x, origin[1] + y]
    };
    for element in paint_order(scene) {
        if connector_world_points(element).is_some() {
            continue;
        }
        let rect = drawing_rect(element, &place);
        let color = drawing_ink(element);
        let dashed = element.stroke_style != CanvasStrokeStyle::Solid;
        let tint = faded(color, if dashed { 0.0 } else { 0.08 });
        let radius = match element.shape {
            CanvasElementKindV1::Ellipse => rect.w.min(rect.h) * 0.5,
            CanvasElementKindV1::Rectangle { .. } => 4.0,
            CanvasElementKindV1::Diamond => continue,
            // The text of a drawing is not readable this small: a quiet line stands for it.
            _ => {
                let quiet = faded(theme::text_subtle(), 0.5);
                bar(window, rect.center(), rect.w, 1.6, quiet);
                continue;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipelines_v4::blocks::type_size;

    /// The grid of the latency scenario paints a handful of paths, not one for each link: the
    /// renderer pays for every path (`ADR-039`).
    #[test]
    fn a_whole_grid_of_thumbnails_shares_its_paths() {
        let (tiles, _, layout) = crate::performance_pipelines_v4::build_scale_tiles();
        let (mut links, mut outlines) = (Lines::default(), Lines::default());
        let mut edges = 0;
        for tile in &tiles {
            let view = crate::pipelines_v4::stage::TileView::new(tile, &layout);
            edges += view.thumbnail.edges.len();
            let nodes = &view.graph.nodes;
            thumbnail_links(&mut links, [0.0, 0.0], 0.4, &view.thumbnail, nodes, 1.0);
            thumbnail_outlines(&mut outlines, [0.0, 0.0], 0.4, &view.thumbnail, nodes, 1.0);
        }
        assert!(edges >= 100, "{edges} links");
        let paths = [&links, &outlines].map(|lines| lines.strokes.len() + lines.fills.len());
        assert!(paths.iter().sum::<usize>() <= 6, "{paths:?}");
    }

    #[test]
    fn a_flight_draws_few_letter_sizes_and_lands_on_one_it_has() {
        let sizes = |flying: bool| {
            (20..=72)
                .map(|scale| f32::from(type_size(13.5 * scale as f32 * 0.01, flying)))
                .map(|size| (size * 2.0) as u32)
                .collect::<std::collections::BTreeSet<_>>()
        };
        let flying = sizes(true);
        assert!(flying.len() <= 8, "{flying:?}");
        let resting = f32::from(type_size(13.5 * 0.72, false));
        assert!(flying.contains(&((resting * 2.0) as u32)), "{resting}");
    }
}
