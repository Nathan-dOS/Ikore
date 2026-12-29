use gpui::{BoxShadow, FontWeight, Rgba, rgb, rgba};
use ikore_core::llm::AgentRole;

use crate::appearance::profiles::{self, Palette, agent_place};

/// Active colour theme for the v4 interface (`4.6.3`, `N246`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub const fn id(self) -> &'static str {
        self.as_str()
    }

    pub fn from_str_opt(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }

    pub fn from_id(value: &str) -> Option<Self> {
        Self::from_str_opt(value)
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

/// The Sky of the Observatory: always night, in both themes (`N199`). Nothing here follows the
/// theme of the app.
pub(crate) mod night {
    use gpui::{Rgba, rgb, rgba};

    macro_rules! ink {
        ($($(#[$doc:meta])* $name:ident = $hex:literal;)*) => {
            $($(#[$doc])* pub(crate) fn $name() -> Rgba { rgb($hex) })*
        };
    }

    ink! {
        /// Behind everything, before its picture is there.
        ground = 0x03050b;
        note = 0xeef3ff;
        faint_note = 0xe3ebff;
        halo = 0x8fb0ff;
        glow = 0xb9cdff;
        star = 0xf4f8ff;
        star_halo = 0x9fbaff;
        star_glow = 0xc3d5ff;
        star_unsure = 0xb9c4da;
        star_planned = 0xcfd9ee;
        star_rays = 0xeaf1ff;
        stem = 0x86a9e0;
        /// What asks to be repaired.
        amber = 0xffb35c;
        amber_glow = 0xffc27a;
        amber_core = 0xffd29c;
        amber_text = 0xffd3a3;
        /// What an agent reads now, and the way it read.
        live = 0x9fd0ff;
        trail = 0x7cc4ff;
        trail_ground = 0x0b2236;
        trail_text = 0xcfe9ff;
        line = 0x9fb4dc;
        line_out = 0x9fc2ff;
        line_in = 0x8a9cc4;
        line_tip = 0xe3eeff;
        line_text = 0xa9bde4;
        border = 0x8ea3d0;
        region = 0xb4c6ea;
        region_part = 0x7f93bd;
        region_inside = 0x93a8d4;
        name = 0xc9d6f0;
        title = 0xeef3ff;
        about = 0x9fb2d6;
        /// The words of what floats over the Sky.
        text = 0xe6ebf1;
        text_soft = 0xc9d4e4;
        text_muted = 0x9aa5b4;
        text_code = 0x8fa3c4;
        edge = 0x2a3444;
        hover = 0x1a2230;
    }

    /// The ground of what floats over the Sky.
    pub(crate) fn plate() -> Rgba {
        rgba(0x090d_15ee)
    }

    /// Behind the word of a Line.
    pub(crate) fn line_plate() -> Rgba {
        rgba(0x0609_10e0)
    }
}

#[cfg(test)]
pub(crate) struct ThemeTestGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
    previous: profiles::Look,
}

#[cfg(test)]
impl ThemeTestGuard {
    pub(crate) fn new() -> Self {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous = profiles::active();
        Self {
            _lock: lock,
            previous,
        }
    }
}

#[cfg(test)]
impl Drop for ThemeTestGuard {
    fn drop(&mut self) {
        profiles::set_active(self.previous);
    }
}

/// The mode of the look in use (`Dark` by default).
pub fn mode() -> ThemeMode {
    profiles::active().mode
}

/// Changes the mode of the look in use, and nothing else. It is for tests and the visual QA: a
/// person changes it through `appearance::service`, which saves the choice first.
#[cfg(test)]
pub fn set_mode(mode: ThemeMode) {
    profiles::set_active(profiles::active().in_mode(mode));
}

#[inline]
fn colors() -> &'static Palette {
    profiles::active().palette()
}

// Raw values shared with the native caption (`title_bar.rs`).

pub fn canvas_rgb() -> u32 {
    colors().canvas
}

pub fn text_muted_rgb() -> u32 {
    colors().muted
}

pub fn border_rgb() -> u32 {
    colors().divider
}

#[allow(dead_code)]
pub fn is_dark() -> bool {
    mode() == ThemeMode::Dark
}

/// Linear sRGB colour blend matching CSS `color-mix(in srgb, a <ratio>%, b)` (`4.6.5`).
pub fn mix(a: Rgba, b: Rgba, ratio: f32) -> Rgba {
    let t = ratio.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Rgba {
        r: a.r * t + b.r * inv,
        g: a.g * t + b.g * inv,
        b: a.b * t + b.b * inv,
        a: a.a * t + b.a * inv,
    }
}

/// Window backdrop (`--canvas`).
pub fn canvas() -> Rgba {
    rgb(canvas_rgb())
}

/// Interior stage backdrop inside screens (`--bg`, `4.6.3`).
#[allow(dead_code)]
pub fn bg() -> Rgba {
    rgb(colors().bg)
}

/// Primary framed container surface (`--surface`).
pub fn surface() -> Rgba {
    rgb(colors().surface)
}

/// Elevated surface for cards, inputs and secondary controls (`--raised`).
pub fn surface_raised() -> Rgba {
    rgb(colors().raised)
}

/// Hover fill for rows and secondary controls (`--hover`).
pub fn surface_hover() -> Rgba {
    rgb(colors().hover)
}

/// Hairline between regions inside the centre container (`--border`).
pub fn border() -> Rgba {
    rgb(border_rgb())
}

/// Outline of inputs and secondary buttons (`--border-strong`).
pub fn border_strong() -> Rgba {
    rgb(colors().outline)
}

pub fn text() -> Rgba {
    rgb(colors().text)
}

pub fn text_muted() -> Rgba {
    rgb(text_muted_rgb())
}

/// A status colour as the ink of small words over its own soft fill. On a light screen it is
/// darkened until it reads (about 4.5:1); on a dark one it does already.
pub fn pill_ink(ink: Rgba) -> Rgba {
    let look = profiles::active();
    if !look.is_v4() && ink == gray() {
        text_muted()
    } else {
        look.words(ink)
    }
}

/// Opaque soft fill for semantic status and method pills in profiles, preserving the v4 mix in v4.
pub(crate) fn pill_ground(tone: Rgba, legacy: Rgba) -> Rgba {
    if profiles::active().is_v4() {
        legacy
    } else if tone == success() {
        success_soft()
    } else if tone == danger() {
        danger_soft()
    } else if tone == warning() || tone == amber() {
        warning_soft()
    } else if tone == needs() {
        needs_soft()
    } else if tone == running() {
        running_soft()
    } else if tone == purple() {
        purple_soft()
    } else if tone == accent() {
        accent_soft()
    } else if tone == gray() {
        surface_raised()
    } else {
        legacy
    }
}

/// Ink for a semantic label that used the mark itself in v4. A badge
/// already darkened by v4 continues to use `pill_ink`. Agent names use
/// their role, since an agent and a state can share a mark.
pub(crate) fn words(mark: Rgba) -> Rgba {
    let look = profiles::active();
    if look.is_v4() {
        mark
    } else if mark == gray() {
        text_muted()
    } else {
        look.words(mark)
    }
}

/// Syntax colours are approved over these opaque grounds, including the
/// quietest comment and the weakest keyword in a selected diff.
pub(crate) fn code_selection(legacy: Rgba) -> Rgba {
    if profiles::active().is_v4() {
        legacy
    } else {
        rgb(colors().picked)
    }
}

pub(crate) fn diff_ground(mark: Rgba, legacy: Rgba) -> Rgba {
    if profiles::active().is_v4() {
        legacy
    } else if mark == success() {
        rgb(colors().added)
    } else {
        rgb(colors().removed)
    }
}

/// Eyebrows and tertiary labels (`--subtle`).
pub fn text_subtle() -> Rgba {
    rgb(colors().subtle)
}

pub fn accent() -> Rgba {
    rgb(colors().accent)
}

/// Primary-button hover.
pub fn accent_hover() -> Rgba {
    rgb(colors().accent_hover)
}

pub fn accent_soft() -> Rgba {
    rgb(colors().accent_soft)
}

/// The chosen row of a list that stands on the canvas itself. The soft fill was mixed for the
/// surfaces: on the canvas of a light look it may show less than the row under the pointer, and
/// the chosen row is then a piece of the surface.
pub(crate) fn chosen_on_canvas() -> Rgba {
    let apart = |a: Rgba, b: Rgba| {
        let part = |a: f32, b: f32| (a - b).powi(2);
        part(a.r, b.r) + part(a.g, b.g) + part(a.b, b.b)
    };
    let soft = accent_soft();
    // By the square: under three quarters of what the row under the pointer shows.
    let enough = 0.5625 * apart(surface_hover(), canvas());
    if profiles::active().is_v4() || apart(soft, canvas()) > enough {
        soft
    } else {
        surface()
    }
}

/// High-contrast text painted on top of solid `accent()` controls.
pub fn on_accent() -> Rgba {
    rgb(colors().on_accent)
}

/// Attention / waiting-on-developer highlight (`--needs`, `4.6.3`).
pub fn needs() -> Rgba {
    rgb(colors().needs.mark)
}

/// Soft fill for waiting-on-developer chips and badges (`--needs-soft`, `4.6.3`).
pub fn needs_soft() -> Rgba {
    rgb(colors().needs_soft)
}

/// Foreground and background of a compact attention badge (for example the HITL counter in the
/// status bar). Keeps v4's solid badge in v4 and guarantees readable contrast in all profiles.
pub(crate) fn attention_badge() -> (Rgba, Rgba) {
    if profiles::active().is_v4() {
        (on_accent(), needs())
    } else {
        (words(needs()), needs_soft())
    }
}

/// In-flight work (a running stage, a held runtime slot).
pub fn running() -> Rgba {
    rgb(colors().running)
}

pub fn running_soft() -> Rgba {
    rgb(colors().running_soft)
}

pub fn purple() -> Rgba {
    rgb(colors().purple.mark)
}

pub fn purple_soft() -> Rgba {
    rgb(colors().purple_soft)
}

pub fn success() -> Rgba {
    rgb(colors().success)
}

pub fn success_soft() -> Rgba {
    rgb(colors().success_soft)
}

pub fn danger() -> Rgba {
    rgb(colors().danger)
}

pub fn warning() -> Rgba {
    rgb(colors().warning.mark)
}

pub fn warning_soft() -> Rgba {
    rgb(colors().warning_soft)
}

pub fn danger_soft() -> Rgba {
    rgb(colors().danger_soft)
}

/// Amber highlight (`--amber`, `4.6.3`).
#[allow(dead_code)]
pub fn amber() -> Rgba {
    rgb(colors().amber.mark)
}

/// Neutral cancelled / quiet status tone (`--gray`, `4.6.3`, `N165`).
pub fn gray() -> Rgba {
    rgb(colors().gray)
}

/// Subtle canvas edge stroke (`--edge`).
#[allow(dead_code)]
pub fn edge() -> Rgba {
    rgb(colors().edge)
}

/// Canvas dot grid (`--grid`).
#[allow(dead_code)]
pub fn grid() -> Rgba {
    rgb(colors().grid)
}

/// Rail active marker and hover grey derived from the active palette (`R143`, `N305`):
/// `color-mix(in srgb, var(--text) 10%, var(--canvas))`.
pub fn rail_marker_bg() -> Rgba {
    rgb(colors().marker)
}

/// Card and popover elevation shadow (`0 8px 28px rgba(0,0,0,.45)` in dark, `4.6.3`). A flat
/// profile has none.
pub fn card_shadow() -> Vec<BoxShadow> {
    profiles::active().card_shadow()
}

/// Floating window and command palette shadow (`0 18px 48px rgba(0,0,0,.5)` in dark, `4.6.3`).
pub fn floating_shadow() -> Vec<BoxShadow> {
    profiles::active().floating_shadow()
}

pub const HOVER_OPACITY: f32 = 0.85;

pub fn hover_bg() -> Rgba {
    surface_hover()
}

// Spacing scale (`4.6.3`: 4, 6, 8, 10, 12, 14, 16, 20 px).
#[allow(dead_code)]
pub const SPACING_XS: f32 = 4.0;
#[allow(dead_code)]
pub const SPACING_6: f32 = 6.0;
#[allow(dead_code)]
pub const SPACING_SM: f32 = 8.0;
#[allow(dead_code)]
pub const SPACING_10: f32 = 10.0;
#[allow(dead_code)]
pub const SPACING_MD: f32 = 12.0;
#[allow(dead_code)]
pub const SPACING_14: f32 = 14.0;
#[allow(dead_code)]
pub const SPACING_LG: f32 = 16.0;
#[allow(dead_code)]
pub const SPACING_XL: f32 = 20.0;

// Corner radii (`4.6.3`).
#[allow(dead_code)]
pub const RADIUS_BTN: f32 = 6.0;
pub const RADIUS_MD: f32 = 8.0;

/// Backdrop scrim colour for modals and the `Ctrl+K` command palette.
pub fn scrim() -> Rgba {
    match mode() {
        ThemeMode::Dark => rgba(0x04060acc),
        ThemeMode::Light => rgba(0x0f172a55),
    }
}

/// The backdrop of a window that had a darkness of its own in the v4, `before`.
pub(crate) fn backdrop(before: u32) -> Rgba {
    if profiles::active().is_v4() {
        rgba(before)
    } else {
        scrim()
    }
}

#[allow(dead_code)]
pub const RADIUS_ROW: f32 = 8.0;
#[allow(dead_code)]
pub const RADIUS_CARD: f32 = 10.0;
#[allow(dead_code)]
pub const RADIUS_MODAL: f32 = 12.0;
#[allow(dead_code)]
pub const RADIUS_PILL: f32 = 14.0;

// Typography (`4.6.3`). The families and the weight of the emphasis belong to the look in use
// (`appearance/typography.rs`); the sizes are the same in all of them.

/// Titles, text, controls and details.
pub(crate) fn ui_font() -> &'static str {
    profiles::active().profile.typography.interface
}

/// Code, paths, symbols and hashes.
pub(crate) fn code_font() -> &'static str {
    profiles::active().profile.typography.code
}

/// What a command prints, in cells of one width. The same typeface as code.
pub(crate) fn terminal_font() -> &'static str {
    profiles::active().profile.typography.code
}

/// The weight of a name that stands out.
pub(crate) fn strong() -> FontWeight {
    profiles::active().profile.typography.strong
}

#[allow(dead_code)]
pub const FONT_SIZE_META: f32 = 11.0;
#[allow(dead_code)]
pub const FONT_SIZE_SECONDARY: f32 = 12.0;
#[allow(dead_code)]
pub const FONT_SIZE_BASE: f32 = 13.0;
#[allow(dead_code)]
pub const FONT_SIZE_PAGE: f32 = 17.0;

pub fn agent_color(role: AgentRole) -> Rgba {
    rgb(colors().agents[agent_place(role)].0)
}

/// Keep role identity through to the glyph. A Contract mark, for example,
/// can have the same RGB as a warning but different small text.
pub(crate) fn agent_words(role: AgentRole) -> Rgba {
    rgb(colors().agents[agent_place(role)].1)
}

pub fn agent_soft_color(role: AgentRole) -> Rgba {
    rgb(colors().agents[agent_place(role)].2)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ThemeGuard(ThemeMode);

    impl ThemeGuard {
        fn set(mode: ThemeMode) -> Self {
            let prev = super::mode();
            set_mode(mode);
            Self(prev)
        }
    }

    impl Drop for ThemeGuard {
        fn drop(&mut self) {
            set_mode(self.0);
        }
    }

    #[test]
    fn dark_and_light_palettes_match_v4_spec_4_6_3() {
        let _guard = ThemeGuard::set(ThemeMode::Dark);
        assert_eq!(canvas(), rgb(0x07090d));
        assert_eq!(bg(), rgb(0x0a0d12));
        assert_eq!(surface(), rgb(0x0d1117));
        assert_eq!(surface_raised(), rgb(0x151b23));
        assert_eq!(surface_hover(), rgb(0x1c232d));
        assert_eq!(border(), rgb(0x1f2731));
        assert_eq!(border_strong(), rgb(0x2c3643));
        assert_eq!(text(), rgb(0xe6ebf1));
        assert_eq!(text_muted(), rgb(0x9aa5b4));
        assert_eq!(text_subtle(), rgb(0x5f6b7b));
        assert_eq!(accent(), rgb(0x22d3ee));
        assert_eq!(accent_soft(), rgb(0x0a2630));
        assert_eq!(needs(), rgb(0xff9f5a));
        assert_eq!(needs_soft(), rgb(0x3a2414));
        assert_eq!(amber(), rgb(0xffb35c));
        assert_eq!(gray(), rgb(0x7d8794));
        assert_eq!(card_shadow().len(), 1);
        assert_eq!(floating_shadow().len(), 1);

        set_mode(ThemeMode::Light);
        assert_eq!(canvas(), rgb(0xe8ebf0));
        assert_eq!(bg(), rgb(0xf4f5f7));
        assert_eq!(surface(), rgb(0xffffff));
        assert_eq!(accent(), rgb(0x0891b2));
        assert_eq!(text(), rgb(0x18202a));
        assert_eq!(needs(), rgb(0xd9661a));
        assert_eq!(on_accent(), rgb(0xffffff));
    }

    #[test]
    fn color_mix_blends_channels_and_clamps_ratio() {
        let black = rgb(0x000000);
        let white = rgb(0xffffff);
        let mid = mix(white, black, 0.5);
        assert!((mid.r - 0.5).abs() < 1e-4);
        assert!((mid.g - 0.5).abs() < 1e-4);
        assert!((mid.b - 0.5).abs() < 1e-4);
        assert_eq!(mix(white, black, 2.0), white);
        assert_eq!(mix(white, black, -1.0), black);

        let _guard = ThemeGuard::set(ThemeMode::Dark);
        let marker = rail_marker_bg();
        assert!(marker.r > canvas().r && marker.r < text().r);
        set_mode(ThemeMode::Light);
        let light_marker = rail_marker_bg();
        assert!(light_marker.r < canvas().r && light_marker.r > text().r);
    }

    #[test]
    fn theme_mode_round_trips_strings() {
        assert_eq!(ThemeMode::from_str_opt("dark"), Some(ThemeMode::Dark));
        assert_eq!(ThemeMode::from_str_opt("LIGHT"), Some(ThemeMode::Light));
        assert_eq!(ThemeMode::from_str_opt("unknown"), None);
    }
}
