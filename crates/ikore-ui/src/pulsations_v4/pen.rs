//! What the pulses are drawn with: shapes, letters and lines that share one origin and one
//! opacity. Shapes and letters are cheap and go straight to the frame; lines are gathered by
//! colour first, because the renderer pays for every path (`ADR-039`).

use gpui::{
    App, Background, BorderStyle, Bounds, ContentMask, Font, FontWeight, Pixels, Rgba,
    SharedString, TextRun, Window, font, linear_color_stop, linear_gradient, point, px, quad, size,
};

use crate::pipelines_v4::thumb::{Lines, faded};
use crate::pipelines_v4::world::{Point2, Rect};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Align {
    Left,
    Centre,
    Right,
}

/// A way of writing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ink {
    pub(crate) size: f32,
    pub(crate) color: Rgba,
    pub(crate) weight: FontWeight,
    pub(crate) mono: bool,
}

impl Ink {
    pub(crate) fn new(size: f32, color: Rgba) -> Self {
        Self {
            size,
            color,
            weight: FontWeight::NORMAL,
            mono: false,
        }
    }

    pub(crate) fn strong(self) -> Self {
        Self {
            weight: FontWeight::SEMIBOLD,
            ..self
        }
    }

    pub(crate) fn medium(self) -> Self {
        Self {
            weight: FontWeight::MEDIUM,
            ..self
        }
    }

    pub(crate) fn mono(self) -> Self {
        Self { mono: true, ..self }
    }

    fn font(self) -> Font {
        Font {
            weight: self.weight,
            ..font(if self.mono {
                theme::FONT_MONO
            } else {
                theme::FONT_UI
            })
        }
    }
}

pub(crate) struct Pen<'a> {
    pub(crate) window: &'a mut Window,
    pub(crate) cx: &'a mut App,
    pub(crate) origin: Point2,
    /// How much of everything drawn now shows.
    pub(crate) alpha: f32,
    /// The lines wait for [`Pen::strokes`].
    pub(crate) lines: Lines,
}

impl<'a> Pen<'a> {
    pub(crate) fn new(window: &'a mut Window, cx: &'a mut App, area: Bounds<Pixels>) -> Self {
        Self {
            window,
            cx,
            origin: [f32::from(area.origin.x), f32::from(area.origin.y)],
            alpha: 1.0,
            lines: Lines::default(),
        }
    }

    pub(crate) fn tint(&self, color: Rgba) -> Rgba {
        faded(color, self.alpha)
    }

    pub(crate) fn at(&self, [x, y]: Point2) -> Point2 {
        [self.origin[0] + x, self.origin[1] + y]
    }

    fn bounds(&self, rect: Rect) -> Bounds<Pixels> {
        let [x, y] = self.at([rect.x, rect.y]);
        Bounds::new(
            point(px(x), px(y)),
            size(px(rect.w.max(0.0)), px(rect.h.max(0.0))),
        )
    }

    /// Runs `draw` with only `area` showing, in one layer: shapes under lines under letters,
    /// whatever the order they were asked for.
    pub(crate) fn layer(&mut self, area: Rect, draw: impl FnOnce(&mut Pen<'_>)) {
        let bounds = self.bounds(area);
        let (origin, alpha, cx) = (self.origin, self.alpha, &mut *self.cx);
        self.window
            .with_content_mask(Some(ContentMask { bounds }), |window| {
                window.paint_layer(bounds, |window| {
                    let mut pen = Pen {
                        window,
                        cx,
                        origin,
                        alpha,
                        lines: Lines::default(),
                    };
                    draw(&mut pen);
                    pen.strokes();
                });
            });
    }

    /// Draws at a part of the opacity.
    pub(crate) fn through(&mut self, alpha: f32, draw: impl FnOnce(&mut Self)) {
        let before = self.alpha;
        self.alpha *= alpha;
        draw(self);
        self.alpha = before;
    }

    pub(crate) fn strokes(&mut self) {
        std::mem::take(&mut self.lines).paint(self.window);
    }

    // -------------------------------------------------------------- shapes

    pub(crate) fn fill(&mut self, rect: Rect, color: Rgba) {
        self.fill_with(rect, 0.0, self.tint(color).into());
    }

    pub(crate) fn fill_round(&mut self, rect: Rect, radius: f32, color: Rgba) {
        self.fill_with(rect, radius, self.tint(color).into());
    }

    fn fill_with(&mut self, rect: Rect, radius: f32, background: Background) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        self.window.paint_quad(gpui::PaintQuad {
            corner_radii: px(radius).into(),
            ..gpui::fill(self.bounds(rect), background)
        });
    }

    /// From one colour at the top to another at the bottom.
    pub(crate) fn fill_down(&mut self, rect: Rect, top: Rgba, bottom: Rgba) {
        let (top, bottom) = (self.tint(top), self.tint(bottom));
        self.fill_with(
            rect,
            0.0,
            linear_gradient(
                180.0,
                linear_color_stop(top, 0.0),
                linear_color_stop(bottom, 1.0),
            ),
        );
    }

    /// From one colour at the left to another at the right.
    pub(crate) fn fill_across(&mut self, rect: Rect, left: Rgba, right: Rgba) {
        let (left, right) = (self.tint(left), self.tint(right));
        self.fill_with(
            rect,
            0.0,
            linear_gradient(
                90.0,
                linear_color_stop(left, 0.0),
                linear_color_stop(right, 1.0),
            ),
        );
    }

    /// The slanted lines of a wait.
    pub(crate) fn hatch(&mut self, rect: Rect, color: Rgba) {
        let color: gpui::Hsla = self.tint(color).into();
        self.fill_with(rect, 0.0, gpui::pattern_slash(color, 1.0, 3.0));
    }

    /// A wait over the bar of who waited: nobody worked there, so the bar does not show through.
    pub(crate) fn wait(&mut self, rect: Rect, color: Rgba) {
        self.fill(rect, crate::theme::surface());
        self.hatch(rect, color);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn frame(
        &mut self,
        rect: Rect,
        radius: f32,
        ground: Rgba,
        width: f32,
        edge: Rgba,
        dashed: bool,
    ) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        self.window.paint_quad(quad(
            self.bounds(rect),
            px(radius),
            self.tint(ground),
            px(width),
            self.tint(edge),
            if dashed {
                BorderStyle::Dashed
            } else {
                BorderStyle::Solid
            },
        ));
    }

    /// Only the edge of a shape.
    pub(crate) fn outline(&mut self, rect: Rect, radius: f32, width: f32, edge: Rgba) {
        self.frame(rect, radius, faded(edge, 0.0), width, edge, false);
    }

    pub(crate) fn disc(&mut self, [x, y]: Point2, radius: f32, color: Rgba) {
        let rect = Rect::new(x - radius, y - radius, radius * 2.0, radius * 2.0);
        self.fill_round(rect, radius, color);
    }

    pub(crate) fn ring(&mut self, [x, y]: Point2, radius: f32, width: f32, color: Rgba) {
        let rect = Rect::new(x - radius, y - radius, radius * 2.0, radius * 2.0);
        self.outline(rect, radius, width, color);
    }

    /// A level line from `from` to `to`, `width` thick, as a shape.
    pub(crate) fn level(&mut self, from: f32, to: f32, y: f32, width: f32, color: Rgba) {
        if to > from {
            self.fill(Rect::new(from, y - width * 0.5, to - from, width), color);
        }
    }

    /// The same, broken in dashes.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dashes(
        &mut self,
        from: f32,
        to: f32,
        y: f32,
        width: f32,
        color: Rgba,
        on: f32,
        off: f32,
    ) {
        // What is off the screen is not worth a dash.
        let right = f32::from(self.window.viewport_size().width);
        let skipped = ((-self.origin[0] - from) / (on + off)).floor().max(0.0);
        let mut x = from + skipped * (on + off);
        let to = to.min(right - self.origin[0]);
        while x < to {
            self.level(x, (x + on).min(to), y, width, color);
            x += on + off;
        }
    }

    pub(crate) fn upright(&mut self, x: f32, from: f32, to: f32, width: f32, color: Rgba) {
        let (top, bottom) = (from.min(to), from.max(to));
        self.fill(Rect::new(x - width * 0.5, top, width, bottom - top), color);
    }

    // -------------------------------------------------------------- lines

    pub(crate) fn stroke(&mut self, points: &[Point2], width: f32, color: Rgba) {
        let color = self.tint(color);
        let points: Vec<Point2> = points.iter().map(|point| self.at(*point)).collect();
        self.lines.polyline(&points, false, width, color);
    }

    pub(crate) fn curve(
        &mut self,
        curve: [Point2; 4],
        width: f32,
        color: Rgba,
        dash: Option<[f32; 2]>,
    ) {
        let curve = curve.map(|point| self.at(point));
        let color = self.tint(color);
        self.lines.curve(&curve, width, color, dash);
    }

    pub(crate) fn head(&mut self, tip: Point2, direction: Point2, length: f32, color: Rgba) {
        let (tip, color) = (self.at(tip), self.tint(color));
        self.lines.arrow_head(tip, direction, length, color);
    }

    pub(crate) fn cross(&mut self, [x, y]: Point2, reach: f32, width: f32, color: Rgba) {
        self.stroke(
            &[[x - reach, y - reach], [x + reach, y + reach]],
            width,
            color,
        );
        self.stroke(
            &[[x + reach, y - reach], [x - reach, y + reach]],
            width,
            color,
        );
    }

    pub(crate) fn tick(&mut self, [x, y]: Point2, reach: f32, width: f32, color: Rgba) {
        self.stroke(
            &[
                [x - reach * 0.7, y],
                [x - reach * 0.15, y + reach * 0.55],
                [x + reach * 0.8, y - reach * 0.6],
            ],
            width,
            color,
        );
    }

    /// A small diamond: a checkpoint.
    pub(crate) fn diamond(&mut self, [x, y]: Point2, reach: f32, color: Rgba) {
        let color = self.tint(color);
        let points = [
            [x, y - reach],
            [x + reach, y],
            [x, y + reach],
            [x - reach, y],
        ]
        .map(|point| self.at(point));
        self.lines.polygon(&points, color);
    }

    // -------------------------------------------------------------- letters

    fn shape(&self, text: SharedString, ink: Ink) -> gpui::ShapedLine {
        let run = TextRun {
            len: text.len(),
            font: ink.font(),
            color: self.tint(ink.color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        self.window
            .text_system()
            .shape_line(text, px(ink.size), &[run], None)
    }

    pub(crate) fn measure(&self, text: &str, ink: Ink) -> f32 {
        f32::from(self.shape(text.to_owned().into(), ink).width)
    }

    /// Writes one line with its baseline at `y`, cut with an ellipsis when it has `room`.
    /// Returns how wide it came out.
    pub(crate) fn write(
        &mut self,
        text: &str,
        [x, y]: Point2,
        ink: Ink,
        align: Align,
        room: Option<f32>,
    ) -> f32 {
        if text.is_empty() || self.alpha * ink.color.a < 0.01 {
            return 0.0;
        }
        let mut line = self.shape(text.to_owned().into(), ink);
        if let Some(room) = room
            && f32::from(line.width) > room
        {
            let dots = self.measure("…", ink);
            if room <= dots {
                return 0.0;
            }
            let mut cut = line.closest_index_for_x(px(room - dots));
            while cut > 0 && !text.is_char_boundary(cut) {
                cut -= 1;
            }
            if cut == 0 {
                return 0.0;
            }
            line = self.shape(format!("{}…", text[..cut].trim_end()).into(), ink);
        }
        let width = f32::from(line.width);
        let left = match align {
            Align::Left => x,
            Align::Centre => x - width * 0.5,
            Align::Right => x - width,
        };
        let [left, baseline] = self.at([left, y]);
        let origin = point(px(left), px(baseline) - line.ascent);
        let height = line.ascent + line.descent;
        line.paint(origin, height, self.window, self.cx).ok();
        width
    }
}

/// A cubic cut at `part`: a line that grows (`N204`).
pub(crate) fn cut_curve(curve: [Point2; 4], part: f32) -> [Point2; 4] {
    let mix = |a: Point2, b: Point2| [a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part];
    let [a, b, c, d] = curve;
    let (ab, bc, cd) = (mix(a, b), mix(b, c), mix(c, d));
    let (abc, bcd) = (mix(ab, bc), mix(bc, cd));
    [a, ab, abc, mix(abc, bcd)]
}

/// From 0 to 1 while `x` goes from `a` to `b`, slow at both ends.
pub(crate) fn ramp(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn mix(a: f32, b: f32, part: f32) -> f32 {
    a + (b - a) * part
}

pub(crate) fn mix_rect(a: Rect, b: Rect, part: f32) -> Rect {
    Rect::new(
        mix(a.x, b.x, part),
        mix(a.y, b.y, part),
        mix(a.w, b.w, part),
        mix(a.h, b.h, part),
    )
}
