//! The face of each provider: the bar alone says whose quota it is, with no letters
//! (`F28-C4-4F-21`). The colour never turns into a warning; the warning goes to the centre.

use std::sync::OnceLock;

use gpui::Rgba;
use ikore_core::terminals::CliBackend;

use crate::appearance::profiles::{Look, PROFILES};
use crate::theme::{self, ThemeMode};

/// Below this much left, the quota is low. Exactly this much is not.
pub(crate) const LOW_PERCENT: f64 = 30.0;
/// Slices of a ring whose colours walk along it.
pub(super) const SLICES: usize = 48;

/// How the bar is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stroke {
    /// One colour, one line.
    Smooth,
    /// One colour in blocks, like the cells of a terminal.
    Blocks,
    /// The colours of the provider, walking along the bar.
    Spectrum,
}

pub(crate) const fn stroke(backend: CliBackend) -> Stroke {
    match backend {
        CliBackend::Antigravity | CliBackend::Gemini => Stroke::Spectrum,
        CliBackend::Opencode => Stroke::Blocks,
        _ => Stroke::Smooth,
    }
}

/// Measured on the provider's own icon. It starts in the blue, so a little quota left never looks
/// all red, which here would read as a failure (`F28-C4-4F-25`).
const ANTIGRAVITY: [(f32, u32); 10] = [
    (0.0, 0x3f8dfc),
    (25.0, 0x5b86ee),
    (35.0, 0x9a7bc0),
    (43.0, 0xf2554a),
    (51.0, 0xf5862f),
    (58.0, 0xe3b437),
    (66.0, 0x9dbf50),
    (76.0, 0x45a5a5),
    (86.0, 0x3f8dfc),
    (100.0, 0x3f8dfc),
];
const GEMINI: [(f32, u32); 4] = [
    (0.0, 0xb877da),
    (45.0, 0xdd6f9c),
    (75.0, 0xcf86c4),
    (100.0, 0xb877da),
];

/// The provider's colour at `at`, from 0 to 100 along the bar, over the grounds of `look`.
pub(crate) fn ink(look: Look, backend: CliBackend, at: f32) -> Rgba {
    match backend {
        CliBackend::Claude => claude(look),
        CliBackend::Antigravity | CliBackend::Gemini => {
            let slice = (at / 100.0 * SLICES as f32).round() as usize;
            table(look, backend)[slice.min(SLICES)]
        }
        _ => gpui::rgb(look.palette().text),
    }
}

type Table = [Rgba; SLICES + 1];

const LOOKS: usize = PROFILES.len() + 1;

/// Claude's colour is worked out once per look so it keeps contrast over the hover halo and card.
fn claude(look: Look) -> Rgba {
    static CLAUDE: [[OnceLock<Rgba>; 2]; LOOKS] = [const { [const { OnceLock::new() }; 2] }; LOOKS];
    let light = look.mode == ThemeMode::Light;
    *CLAUDE[look.place()][usize::from(light)].get_or_init(|| {
        let base = gpui::rgb(if light { 0xc4582f } else { 0xe07f5c });
        adapt(look, base)
    })
}

/// The spectrum is worked out once for each look: the grounds of two profiles are not the same.
fn table(look: Look, backend: CliBackend) -> &'static Table {
    static TABLES: [[OnceLock<Table>; 4]; LOOKS] =
        [const { [const { OnceLock::new() }; 4] }; LOOKS];
    let light = look.mode == ThemeMode::Light;
    let stops: &[(f32, u32)] = if backend == CliBackend::Gemini {
        &GEMINI
    } else {
        &ANTIGRAVITY
    };
    let index = usize::from(backend == CliBackend::Gemini) * 2 + usize::from(light);
    TABLES[look.place()][index].get_or_init(|| {
        std::array::from_fn(|slice| {
            let color = between(stops, slice as f32 * 100.0 / SLICES as f32);
            adapt(look, color)
        })
    })
}

fn adapt(look: Look, color: Rgba) -> Rgba {
    if look.mode == ThemeMode::Light {
        firm(color, |candidate| passes(look, candidate))
    } else {
        lift(color, |candidate| passes(look, candidate))
    }
}

fn snap(color: Rgba) -> Rgba {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
    Rgba {
        r: byte(color.r),
        g: byte(color.g),
        b: byte(color.b),
        a: 1.0,
    }
}

/// Whether `color` holds >= 3.1:1 (dark) or >= 3.15:1 (light) on the canvas, under the pointer
/// hover halo (`marker`), and on every card bar ground (`surface`, `raised`, `lit`).
fn passes(look: Look, color: Rgba) -> bool {
    let p = look.palette();
    let canvas = gpui::rgb(p.canvas);
    let marker = gpui::rgb(p.marker);
    let surface = gpui::rgb(p.surface);
    let raised = gpui::rgb(p.raised);
    let lit = gpui::rgb(p.lit);
    let least = if look.mode == ThemeMode::Light {
        3.15
    } else {
        3.1
    };
    let inner = snap(theme::mix(color, canvas, inner_tone(look.mode)));
    let slim = snap(theme::mix(color, raised, 0.8));
    contrast(inner, canvas) >= least
        && contrast(inner, marker) >= least
        && [surface, raised, lit]
            .into_iter()
            .all(|ground| contrast(slim, ground) >= least && contrast(color, ground) >= least)
}

fn between(stops: &[(f32, u32)], at: f32) -> Rgba {
    let next = stops
        .iter()
        .position(|(place, _)| *place >= at)
        .unwrap_or(stops.len() - 1)
        .max(1);
    let ((p0, c0), (p1, c1)) = (stops[next - 1], stops[next]);
    let part = ((at - p0) / (p1 - p0)).clamp(0.0, 1.0);
    snap(theme::mix(gpui::rgb(c1), gpui::rgb(c0), part))
}

/// On a light look each colour gets only as dark as it needs to stand out from canvas, hover halo
/// and card grounds, moving away from grey so it stays the same colour.
fn firm(color: Rgba, passes: impl Fn(Rgba) -> bool) -> Rgba {
    let (mut out, mut part) = (color, 1.0_f32);
    while part > 0.4 && !passes(out) {
        part -= 0.03;
        let (r, g, b) = (color.r * part, color.g * part, color.b * part);
        let grey = (r + g + b) / 3.0;
        let away = |value: f32| (grey + (value - grey) * 1.25).clamp(0.0, 1.0);
        out = snap(Rgba {
            r: away(r),
            g: away(g),
            b: away(b),
            a: 1.0,
        });
    }
    out
}

/// On a dark look each colour gets only as light as it needs to stand out from canvas, hover halo
/// and card grounds; looks whose dark grounds already pass stay unchanged (`i == 0`).
fn lift(color: Rgba, passes: impl Fn(Rgba) -> bool) -> Rgba {
    let white = gpui::rgb(0xffffff);
    for step in 0..34 {
        let out = snap(theme::mix(white, color, step as f32 * 0.03));
        if passes(out) {
            return out;
        }
    }
    white
}

const INNER_DARK: f32 = 0.8;
const INNER_LIGHT: f32 = 0.88;
/// How much of the colour the empty part of a bar keeps.
pub(super) const TRACK: f32 = 0.2;

/// The inner ring is a little calmer than the outer one.
pub(super) fn inner_tone(mode: ThemeMode) -> f32 {
    match mode {
        ThemeMode::Dark => INNER_DARK,
        ThemeMode::Light => INNER_LIGHT,
    }
}

/// Contrast of two colours, as WCAG measures it.
pub(crate) fn contrast(a: Rgba, b: Rgba) -> f32 {
    let light = |color: Rgba| {
        let part = |value: f32| {
            if value <= 0.040_45 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * part(color.r) + 0.7152 * part(color.g) + 0.0722 * part(color.b)
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
