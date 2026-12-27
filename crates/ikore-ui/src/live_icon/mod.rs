//! Live icons: an icon as a set of pieces, each one with its own timeline (F28 4F).
//!
//! A piece is a still SVG on the `24 x 24` grid. On every screen refresh the engine works out where
//! each piece is and hands `paint_svg` one matrix, one opacity and, for a line that writes itself,
//! one clip rectangle. Nothing is baked: at 120 Hz an 800 ms scene has 96 different positions. At
//! rest an icon paints one drawing and asks for no frame.
//!
//! Times are in milliseconds and distances in grid units. The scenes were designed for Ikore, in the
//! prototype `Prototipo-v4-Icones-e-Cota.html`.

mod area;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod gallery;
#[rustfmt::skip]
mod scenes;
#[rustfmt::skip]
mod scenes_around;
#[cfg(test)]
mod tests;

use std::borrow::Cow;

use gpui::{
    App, Bounds, ContentMask, Pixels, Rgba, SharedString, TransformationMatrix, Window, point, px,
    size,
};

use crate::animated_icon::ClickEffect;

pub(crate) use area::{LiveArea, current_area};

/// Side of the drawing grid.
const GRID: f32 = 24.0;

/// How a value travels from the previous key to this one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Ease {
    Lin,
    In,
    Out,
    Soft,
    /// Leaves fast, goes past the point and settles exactly on it.
    Spring,
}

impl Ease {
    fn at(self, u: f32) -> f32 {
        match self {
            Self::Lin => u,
            Self::In => u * u,
            Self::Out => crate::motion::ease_out_cubic(u),
            Self::Soft => 0.5 - 0.5 * (std::f32::consts::PI * u).cos(),
            Self::Spring => crate::motion::spring(u, 5.0, 1.5),
        }
    }
}

/// Keys of one value: `(ms, value, how it gets here)`.
pub(crate) type Track = &'static [(f32, f32, Ease)];

/// Value of a track at `t`. Before the first key it holds the first value, after the last the last.
fn at(track: Track, t: f32, rest: f32) -> f32 {
    let Some(first) = track.first() else {
        return rest;
    };
    if t <= first.0 {
        return first.1;
    }
    for pair in track.windows(2) {
        let ((t0, v0, _), (t1, v1, ease)) = (pair[0], pair[1]);
        if t <= t1 {
            return if t1 <= t0 {
                v1
            } else {
                v0 + (v1 - v0) * ease.at((t - t0) / (t1 - t0))
            };
        }
    }
    track[track.len() - 1].1
}

/// Everything about a piece that can change with time.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Motion {
    /// Point the turn, the scale and the slant hold on to.
    pub(crate) pivot: (f32, f32),
    /// Direction of `sx`, in degrees.
    pub(crate) axis: f32,
    pub(crate) x: Track,
    pub(crate) y: Track,
    /// Turn, in degrees.
    pub(crate) r: Track,
    pub(crate) s: Track,
    pub(crate) sx: Track,
    pub(crate) sy: Track,
    /// Slant.
    pub(crate) kx: Track,
    pub(crate) ky: Track,
    /// Opacity.
    pub(crate) o: Track,
}

/// A motion that does not move.
pub(crate) const REST: Motion = Motion {
    pivot: (12.0, 12.0),
    axis: 0.0,
    x: &[],
    y: &[],
    r: &[],
    s: &[],
    sx: &[],
    sy: &[],
    kx: &[],
    ky: &[],
    o: &[],
};

/// What of a piece shows: a rectangle carried by the group. An empty track is an open side.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Clip {
    pub(crate) x0: Track,
    pub(crate) x1: Track,
    pub(crate) y0: Track,
    pub(crate) y1: Track,
}

const OPEN: Clip = Clip {
    x0: &[],
    x1: &[],
    y0: &[],
    y1: &[],
};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Piece {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) name: &'static str,
    /// SVG markup, inside the grid and up to six units around it.
    pub(crate) svg: &'static str,
    /// Exists only while the icon plays.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) born: bool,
    /// Does not follow the group.
    pub(crate) free: bool,
    pub(crate) motion: Motion,
    pub(crate) clip: Option<Clip>,
}

const STILL: Piece = Piece {
    name: "",
    svg: "",
    born: false,
    free: false,
    motion: REST,
    clip: None,
};

#[derive(Debug)]
pub(crate) struct Scene {
    pub(crate) slug: &'static str,
    /// The still drawing.
    pub(crate) rest: &'static str,
    pub(crate) duration_ms: f32,
    pub(crate) click: ClickEffect,
    pub(crate) group: Motion,
    pub(crate) pieces: &'static [Piece],
}

/// Every live icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LiveIcon {
    Home,
    NewWork,
    Projects,
    Forge,
    Pulsations,
    Observatory,
    Pipelines,
    Logs,
    Learning,
    Companion,
    Notes,
    Workspace,
    Settings,
    // Around the rail: the top line, the panels, the buttons and the agents.
    Palette,
    Health,
    Bell,
    PanelOpen,
    PanelClose,
    Repo,
    Branch,
    Play,
    Info,
    Bot,
    Terminal,
    Chip,
    Eye,
}

impl LiveIcon {
    pub(crate) const ALL: [Self; 26] = [
        Self::Home,
        Self::NewWork,
        Self::Projects,
        Self::Forge,
        Self::Pulsations,
        Self::Observatory,
        Self::Pipelines,
        Self::Logs,
        Self::Learning,
        Self::Companion,
        Self::Notes,
        Self::Workspace,
        Self::Settings,
        Self::Palette,
        Self::Health,
        Self::Bell,
        Self::PanelOpen,
        Self::PanelClose,
        Self::Repo,
        Self::Branch,
        Self::Play,
        Self::Info,
        Self::Bot,
        Self::Terminal,
        Self::Chip,
        Self::Eye,
    ];

    /// The ones of the rail, which come first and have the richest scenes.
    #[cfg(test)]
    pub(crate) fn rail() -> &'static [Self] {
        &Self::ALL[..13]
    }

    pub(crate) const fn scene(self) -> &'static Scene {
        match self {
            Self::Home => &scenes::HOME,
            Self::NewWork => &scenes::NEW_WORK,
            Self::Projects => &scenes::PROJECTS,
            Self::Forge => &scenes::FORGE,
            Self::Pulsations => &scenes::PULSATIONS,
            Self::Observatory => &scenes::OBSERVATORY,
            Self::Pipelines => &scenes::PIPELINES,
            Self::Logs => &scenes::LOGS,
            Self::Learning => &scenes::LEARNING,
            Self::Companion => &scenes::COMPANION,
            Self::Notes => &scenes::NOTES,
            Self::Workspace => &scenes::WORKSPACE,
            Self::Settings => &scenes::SETTINGS,
            Self::Palette => &scenes_around::PALETTE,
            Self::Health => &scenes_around::HEALTH,
            Self::Bell => &scenes_around::BELL,
            Self::PanelOpen => &scenes_around::PANEL_OPEN,
            Self::PanelClose => &scenes_around::PANEL_CLOSE,
            Self::Repo => &scenes_around::REPO,
            Self::Branch => &scenes_around::BRANCH,
            Self::Play => &scenes_around::PLAY,
            Self::Info => &scenes_around::INFO,
            Self::Bot => &scenes_around::BOT,
            Self::Terminal => &scenes_around::TERMINAL,
            Self::Chip => &scenes_around::CHIP,
            Self::Eye => &scenes_around::EYE,
        }
    }
}

/// `x' = a x + c y + e`, `y' = b x + d y + f`, as `matrix()` writes it in an SVG.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Mat(pub(crate) [f32; 6]);

impl Mat {
    pub(crate) const UNIT: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// `self` after `inner`.
    pub(crate) fn then(self, inner: Self) -> Self {
        let (m, n) = (self.0, inner.0);
        Self([
            m[0] * n[0] + m[2] * n[1],
            m[1] * n[0] + m[3] * n[1],
            m[0] * n[2] + m[2] * n[3],
            m[1] * n[2] + m[3] * n[3],
            m[0] * n[4] + m[2] * n[5] + m[4],
            m[1] * n[4] + m[3] * n[5] + m[5],
        ])
    }

    /// The same movement for `paint_svg`, whose matrix works on the window's device pixels.
    /// `origin` is where the grid starts there and `unit` how many of them one grid unit takes.
    fn on_device(self, origin: (f32, f32), unit: f32) -> TransformationMatrix {
        let m = self.0;
        TransformationMatrix {
            rotation_scale: [[m[0], m[2]], [m[1], m[3]]],
            translation: [
                origin.0 + unit * m[4] - m[0] * origin.0 - m[2] * origin.1,
                origin.1 + unit * m[5] - m[1] * origin.0 - m[3] * origin.1,
            ],
        }
    }
}

impl Mat {
    /// The same movement for a drawing that fills `bounds`.
    pub(crate) fn in_window(self, bounds: Bounds<Pixels>, factor: f32) -> TransformationMatrix {
        if self == Self::UNIT {
            return TransformationMatrix::unit();
        }
        self.on_device(
            (
                f32::from(bounds.origin.x) * factor,
                f32::from(bounds.origin.y) * factor,
            ),
            f32::from(bounds.size.width) * factor / GRID,
        )
    }
}

impl Motion {
    /// Where this motion is at `t`.
    pub(crate) fn matrix(&self, t: f32) -> Mat {
        let (px, py) = self.pivot;
        let s = at(self.s, t, 1.0);
        let (sx, sy) = (s * at(self.sx, t, 1.0), s * at(self.sy, t, 1.0));
        let (kx, ky) = (at(self.kx, t, 0.0), at(self.ky, t, 0.0));
        let (sin, cos) = at(self.r, t, 0.0).to_radians().sin_cos();
        let mut m = Mat([
            cos,
            sin,
            -sin,
            cos,
            px + at(self.x, t, 0.0),
            py + at(self.y, t, 0.0),
        ]);
        if self.axis != 0.0 {
            let (n, c) = self.axis.to_radians().sin_cos();
            m = m
                .then(Mat([c, n, -n, c, 0.0, 0.0]))
                .then(Mat([sx, 0.0, 0.0, sy, 0.0, 0.0]))
                .then(Mat([c, -n, n, c, 0.0, 0.0]));
        } else {
            m = m.then(Mat([sx, 0.0, 0.0, sy, 0.0, 0.0]));
        }
        if kx != 0.0 || ky != 0.0 {
            m = m.then(Mat([1.0, ky, kx, 1.0, 0.0, 0.0]));
        }
        m.then(Mat([1.0, 0.0, 0.0, 1.0, -px, -py]))
    }
}

/// One piece at one instant: what a single `paint_svg` receives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PieceFrame {
    pub(crate) matrix: Mat,
    pub(crate) opacity: f32,
    /// Left, top, right, bottom, on the grid.
    pub(crate) clip: Option<[f32; 4]>,
}

impl Clip {
    /// The mask of the window has no turn, so a group that turns only moves and scales the clip.
    fn on(&self, t: f32, group: Mat) -> [f32; 4] {
        let g = group.0;
        let (x0, x1) = (at(self.x0, t, -8.0), at(self.x1, t, 32.0));
        let (y0, y1) = (at(self.y0, t, -12.0), at(self.y1, t, 32.0));
        let (xa, xb) = (g[0] * x0 + g[4], g[0] * x1 + g[4]);
        let (ya, yb) = (g[3] * y0 + g[5], g[3] * y1 + g[5]);
        [xa.min(xb), ya.min(yb), xa.max(xb), ya.max(yb)]
    }
}

impl Scene {
    /// Every piece at `t`, in painting order, with the click's movement on top.
    pub(crate) fn frame(&self, t: f32, click: Mat) -> impl Iterator<Item = PieceFrame> + '_ {
        let group = click.then(self.group.matrix(t));
        self.pieces.iter().map(move |piece| {
            let base = if piece.free { click } else { group };
            PieceFrame {
                matrix: base.then(piece.motion.matrix(t)),
                opacity: at(piece.motion.o, t, 1.0).clamp(0.0, 1.0),
                clip: piece.clip.map(|clip| clip.on(t, base)),
            }
        })
    }
}

/// Paints an icon: at rest without `play_ms`, else where its pieces are at that instant.
pub(crate) fn paint(
    icon: LiveIcon,
    bounds: Bounds<Pixels>,
    play_ms: Option<f32>,
    click: Mat,
    color: Rgba,
    window: &mut Window,
    cx: &mut App,
) {
    let scene = icon.scene();
    let factor = window.scale_factor();
    let origin = (
        f32::from(bounds.origin.x) * factor,
        f32::from(bounds.origin.y) * factor,
    );
    let side = (f32::from(bounds.size.width) * factor).round().max(1.0);
    let unit = side / GRID;

    let Some(t) = play_ms else {
        let path = SharedString::from(format!("live/{}/rest.svg", scene.slug));
        let matrix = click.on_device(origin, unit);
        let _ = window.paint_svg(bounds, path, matrix, color.into(), cx);
        return;
    };

    // A piece may leave the grid, so its picture carries a margin. The margin is a whole number of
    // device pixels: the picture is not resampled and a piece at rest matches the still drawing.
    let pad = (side / 4.0).ceil();
    let picture = Bounds {
        origin: point(
            bounds.origin.x - px(pad / factor),
            bounds.origin.y - px(pad / factor),
        ),
        size: size(
            px((side + 2.0 * pad) / factor),
            px((side + 2.0 * pad) / factor),
        ),
    };
    let grid = f32::from(bounds.size.width) / GRID;
    for (index, frame) in scene.frame(t, click).enumerate() {
        if frame.opacity <= 0.004 {
            continue;
        }
        let path = SharedString::from(format!("live/{}/{index}@{side}+{pad}.svg", scene.slug));
        let matrix = frame.matrix.on_device(origin, unit);
        let ink = gpui::Hsla::from(color).opacity(frame.opacity);
        let mask = frame.clip.map(|[x0, y0, x1, y1]| ContentMask {
            bounds: Bounds {
                origin: point(
                    bounds.origin.x + px(x0 * grid),
                    bounds.origin.y + px(y0 * grid),
                ),
                size: size(px((x1 - x0) * grid), px((y1 - y0) * grid)),
            },
        });
        window.with_content_mask(mask, |window| {
            let _ = window.paint_svg(picture, path, matrix, ink, cx);
        });
    }
}

/// The drawings behind `live/...`, made on request and kept by the atlas.
pub(crate) fn load_asset(path: &str) -> Option<Cow<'static, [u8]>> {
    let (slug, file) = path.strip_prefix("live/")?.split_once('/')?;
    let scene = LiveIcon::ALL
        .into_iter()
        .map(LiveIcon::scene)
        .find(|scene| scene.slug == slug)?;
    let file = file.strip_suffix(".svg")?;
    let (markup, margin) = if file == "rest" {
        (scene.rest, 0.0)
    } else {
        let (index, picture) = file.split_once('@')?;
        let (side, pad) = picture.split_once('+')?;
        let (side, pad): (f32, f32) = (side.parse().ok()?, pad.parse().ok()?);
        if side <= 0.0 {
            return None;
        }
        (
            scene.pieces.get(index.parse::<usize>().ok()?)?.svg,
            pad * GRID / side,
        )
    };
    Some(Cow::Owned(document(markup, margin).into_bytes()))
}

fn document(markup: &str, margin: f32) -> String {
    let side = GRID + 2.0 * margin;
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{side}" height="{side}" viewBox="{start} {start} {side} {side}" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">{markup}</svg>"#,
        start = -margin,
    )
}
