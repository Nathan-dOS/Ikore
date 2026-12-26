use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{BoxShadow, FontWeight, Rgba, point, px, rgb, rgba};
use ikore_core::llm::AgentRole;

use crate::appearance::typography;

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

static ACTIVE_THEME: AtomicU8 = AtomicU8::new(0);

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
    previous: ThemeMode,
}

#[cfg(test)]
impl ThemeTestGuard {
    pub(crate) fn new() -> Self {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous = mode();
        Self {
            _lock: lock,
            previous,
        }
    }
}

#[cfg(test)]
impl Drop for ThemeTestGuard {
    fn drop(&mut self) {
        set_mode(self.previous);
    }
}

/// Returns the active UI theme (`Dark` by default).
pub fn mode() -> ThemeMode {
    match ACTIVE_THEME.load(Ordering::Relaxed) {
        1 => ThemeMode::Light,
        _ => ThemeMode::Dark,
    }
}

/// Switches the active UI theme immediately across the shell (`4.6.3`).
pub fn set_mode(mode: ThemeMode) {
    ACTIVE_THEME.store(
        match mode {
            ThemeMode::Dark => 0,
            ThemeMode::Light => 1,
        },
        Ordering::Relaxed,
    );
}

#[inline]
fn pick(dark_hex: u32, light_hex: u32) -> u32 {
    match mode() {
        ThemeMode::Dark => dark_hex,
        ThemeMode::Light => light_hex,
    }
}

/// Raw values shared with the native caption (`title_bar.rs`) for the active theme.
pub const CANVAS_RGB: u32 = 0x07090d;
pub const TEXT_MUTED_RGB: u32 = 0x9aa5b4;
pub const BORDER_RGB: u32 = 0x1f2731;

pub fn canvas_rgb() -> u32 {
    pick(CANVAS_RGB, 0xe8ebf0)
}

pub fn text_muted_rgb() -> u32 {
    pick(TEXT_MUTED_RGB, 0x566170)
}

pub fn border_rgb() -> u32 {
    pick(BORDER_RGB, 0xe1e5ea)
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
    rgb(pick(0x0a0d12, 0xf4f5f7))
}

/// Primary framed container surface (`--surface`).
pub fn surface() -> Rgba {
    rgb(pick(0x0d1117, 0xffffff))
}

/// Elevated surface for cards, inputs and secondary controls (`--raised`).
pub fn surface_raised() -> Rgba {
    rgb(pick(0x151b23, 0xf6f7f9))
}

/// Hover fill for rows and secondary controls (`--hover`).
pub fn surface_hover() -> Rgba {
    rgb(pick(0x1c232d, 0xeceff3))
}

/// Hairline between regions inside the centre container (`--border`).
pub fn border() -> Rgba {
    rgb(border_rgb())
}

/// Outline of inputs and secondary buttons (`--border-strong`).
pub fn border_strong() -> Rgba {
    rgb(pick(0x2c3643, 0xcfd6de))
}

pub fn text() -> Rgba {
    rgb(pick(0xe6ebf1, 0x18202a))
}

pub fn text_muted() -> Rgba {
    rgb(text_muted_rgb())
}

/// A status colour as the ink of small words over its own soft fill. On a light screen it is
/// darkened until it reads (about 4.5:1); on a dark one it does already.
pub fn pill_ink(ink: Rgba) -> Rgba {
    if is_dark() {
        ink
    } else {
        mix(ink, text(), 0.7)
    }
}

/// Eyebrows and tertiary labels (`--subtle`).
pub fn text_subtle() -> Rgba {
    rgb(pick(0x5f6b7b, 0x8b95a3))
}

pub fn accent() -> Rgba {
    rgb(pick(0x22d3ee, 0x0891b2))
}

/// Primary-button hover.
pub fn accent_hover() -> Rgba {
    rgb(pick(0x67e8f9, 0x0e7490))
}

pub fn accent_soft() -> Rgba {
    rgb(pick(0x0a2630, 0xdff4f9))
}

/// High-contrast text painted on top of solid `accent()` controls.
pub fn on_accent() -> Rgba {
    rgb(pick(0x04141a, 0xffffff))
}

/// Attention / waiting-on-developer highlight (`--needs`, `4.6.3`).
pub fn needs() -> Rgba {
    rgb(pick(0xff9f5a, 0xd9661a))
}

/// Soft fill for waiting-on-developer chips and badges (`--needs-soft`, `4.6.3`).
pub fn needs_soft() -> Rgba {
    rgb(pick(0x3a2414, 0xfdeadb))
}

/// In-flight work (a running stage, a held runtime slot).
pub fn running() -> Rgba {
    rgb(pick(0x73b7ff, 0x2f7fd8))
}

pub fn running_soft() -> Rgba {
    rgb(pick(0x10233a, 0xe3eefb))
}

pub fn purple() -> Rgba {
    rgb(pick(0xa78bfa, 0x7c5ce0))
}

pub fn purple_soft() -> Rgba {
    rgb(pick(0x1e1630, 0xeee8fc))
}

pub fn success() -> Rgba {
    rgb(pick(0x4ade80, 0x1f9d55))
}

pub fn success_soft() -> Rgba {
    rgb(pick(0x0e2a19, 0xe1f5e9))
}

pub fn danger() -> Rgba {
    rgb(pick(0xff7b72, 0xd73a31))
}

pub fn warning() -> Rgba {
    rgb(pick(0xf2c66d, 0xa87800))
}

pub fn warning_soft() -> Rgba {
    rgb(pick(0x40351f, 0xfbf0d4))
}

pub fn danger_soft() -> Rgba {
    rgb(pick(0x421f24, 0xfbe5e3))
}

/// Amber highlight (`--amber`, `4.6.3`).
#[allow(dead_code)]
pub fn amber() -> Rgba {
    rgb(pick(0xffb35c, 0xc9791a))
}

/// Neutral cancelled / quiet status tone (`--gray`, `4.6.3`, `N165`).
pub fn gray() -> Rgba {
    rgb(pick(0x7d8794, 0x8a939f))
}

/// Subtle canvas edge stroke (`--edge`).
#[allow(dead_code)]
pub fn edge() -> Rgba {
    rgb(pick(0x5a6678, 0xa3adb9))
}

/// Canvas dot grid (`--grid`).
#[allow(dead_code)]
pub fn grid() -> Rgba {
    rgb(pick(0x1a212b, 0xe4e8ed))
}

/// Rail active marker and hover grey derived from the active palette (`R143`, `N305`):
/// `color-mix(in srgb, var(--text) 10%, var(--canvas))`.
pub fn rail_marker_bg() -> Rgba {
    mix(text(), canvas(), 0.10)
}

/// Card and popover elevation shadow (`0 8px 28px rgba(0,0,0,.45)` in dark, `4.6.3`).
pub fn card_shadow() -> Vec<BoxShadow> {
    let color = match mode() {
        ThemeMode::Dark => rgba(0x0000_0073),
        ThemeMode::Light => rgba(0x141e_2d24),
    };
    vec![BoxShadow {
        color: color.into(),
        offset: point(px(0.0), px(8.0)),
        blur_radius: px(28.0),
        spread_radius: px(0.0),
    }]
}

/// Floating window and command palette shadow (`0 18px 48px rgba(0,0,0,.5)` in dark, `4.6.3`).
pub fn floating_shadow() -> Vec<BoxShadow> {
    let color = match mode() {
        ThemeMode::Dark => rgba(0x0000_0080),
        ThemeMode::Light => rgba(0x141e_2d38),
    };
    vec![BoxShadow {
        color: color.into(),
        offset: point(px(0.0), px(18.0)),
        blur_radius: px(48.0),
        spread_radius: px(0.0),
    }]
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
    typography::active().interface
}

/// Code, paths, symbols and hashes.
pub(crate) fn code_font() -> &'static str {
    typography::active().code
}

/// What a command prints, in cells of one width. The same typeface as code.
pub(crate) fn terminal_font() -> &'static str {
    typography::active().code
}

/// The weight of a name that stands out.
pub(crate) fn strong() -> FontWeight {
    typography::active().strong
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
    match role {
        AgentRole::IntakeRouter => rgb(pick(0x6ea8fe, 0x2f7fd8)),
        AgentRole::TaskSpecifier => rgb(pick(0xb78cff, 0x7c5ce0)),
        AgentRole::ContractAgent => rgb(pick(0xf2c66d, 0xa87800)),
        AgentRole::BackendAgent => rgb(pick(0x54d6a2, 0x1f9d55)),
        // Red is for failures alone (`N165`), so tests are orange.
        AgentRole::TestAgent => rgb(pick(0xf5a97f, 0xd9661a)),
        AgentRole::Integrator => rgb(pick(0x67d9e8, 0x0891b2)),
        AgentRole::LearningAgent => rgb(pick(0xf08bd5, 0xb83280)),
        AgentRole::FeatureAgent => rgb(pick(0x6bded8, 0x0d9488)),
        AgentRole::Visualizer => rgb(pick(0xc4b5fd, 0x6d28d9)),
        AgentRole::NotesScribe => rgb(pick(0xe0b98a, 0x9a6b2f)),
        // Retired role fallback so historical runs remain legible.
        _ => rgb(pick(0x8bd5ca, 0x0f766e)),
    }
}

pub fn agent_soft_color(role: AgentRole) -> Rgba {
    match role {
        AgentRole::IntakeRouter => rgb(pick(0x192d49, 0xe3eefb)),
        AgentRole::TaskSpecifier => rgb(pick(0x2d2145, 0xeee8fc)),
        AgentRole::ContractAgent => rgb(pick(0x40351f, 0xfbf0d4)),
        AgentRole::BackendAgent => rgb(pick(0x183c33, 0xe1f5e9)),
        AgentRole::TestAgent => rgb(pick(0x40291c, 0xfdeadb)),
        AgentRole::Integrator => rgb(pick(0x173740, 0xdff4f9)),
        AgentRole::LearningAgent => rgb(pick(0x3d2038, 0xfce7f3)),
        AgentRole::FeatureAgent => rgb(pick(0x163d3c, 0xccfbf1)),
        AgentRole::Visualizer => rgb(pick(0x2a2540, 0xede9fe)),
        AgentRole::NotesScribe => rgb(pick(0x3a2f20, 0xf6ecdc)),
        // Retired role fallback so historical runs remain legible.
        _ => rgb(pick(0x1c3a36, 0xe6f4f1)),
    }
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
