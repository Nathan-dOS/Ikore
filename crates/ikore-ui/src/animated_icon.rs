//! Hybrid GPUI vector animation engine for `ikore-ui` (no GIF, WebP, or MP4).
//!
//! Two complementary layers keep every icon unified under the Proposta B Pulso grammar
//! (`24x24`, `1.7` stroke, round caps/joins, monochrome `currentColor`) and vector-crisp
//! through GPUI's `paint_svg` alpha-mask atlas:
//! 1. [`AnimClip`]: 14–16 clean monochrome `.svg` keyframes baked in Proposta B geometry.
//! 2. [`GpuEffect`] & [`ClickEffect`]: native GPU `TransformationMatrix` micro-motion
//!    (rotation, scale, translation around custom pivots) for hover and tactile click confirmation.
//!
//! Every interactive icon responds to both **hover / keyboard focus** and **click confirmation**
//! with a single oneshot cycle, stopping `request_animation_frame()` immediately on completion
//! (`0%` idle repaint overhead). Continuous loops are reserved exclusively for active/loading
//! states, and every animation obeys [`crate::motion::reduced_motion`].

use std::cell::Cell;
use std::f32::consts::PI;
use std::hash::{Hash as _, Hasher as _};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseDownEvent, MouseMoveEvent,
    Pixels, SharedString, Style, TransformationMatrix, Window, point, px, radians, size,
};

use crate::icons::Icon;
use crate::pipeline_status::StatusTone;
use crate::theme;

/// Baked monochrome SVG keyframe sequences (`assets/icons/anim/<slug>/f00.svg`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AnimClip {
    IkoreBrand,
    StatusSaved,
    StatusLoading,
    StatusIdle,
    StatusAttention,
    StatusError,
    InfoTip,
    NavHome,
    NavNewWork,
    NavProjects,
    NavForge,
    NavPulsations,
    NavObservatory,
    NavPipelines,
    NavLogs,
    NavLearning,
    NavChat,
    NavNotes,
    NavCanvas,
    NavWorkspace,
    NavRepo,
    NavBranch,
    NavSettings,
    HeaderHealth,
    HeaderPalette,
    HeaderBell,
    PanelClose,
    PanelOpen,
    ActionPlay,
    AgentsGhost,
    AgentsTerminal,
    AgentsApi,
    AgentsWand,
    AgentsOracle,
}

impl AnimClip {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 34] = [
        Self::IkoreBrand,
        Self::StatusSaved,
        Self::StatusLoading,
        Self::StatusIdle,
        Self::StatusAttention,
        Self::StatusError,
        Self::InfoTip,
        Self::NavHome,
        Self::NavNewWork,
        Self::NavProjects,
        Self::NavForge,
        Self::NavPulsations,
        Self::NavObservatory,
        Self::NavPipelines,
        Self::NavLogs,
        Self::NavLearning,
        Self::NavChat,
        Self::NavNotes,
        Self::NavCanvas,
        Self::NavWorkspace,
        Self::NavRepo,
        Self::NavBranch,
        Self::NavSettings,
        Self::HeaderHealth,
        Self::HeaderPalette,
        Self::HeaderBell,
        Self::PanelClose,
        Self::PanelOpen,
        Self::ActionPlay,
        Self::AgentsGhost,
        Self::AgentsTerminal,
        Self::AgentsApi,
        Self::AgentsWand,
        Self::AgentsOracle,
    ];

    pub(crate) const fn slug(self) -> &'static str {
        match self {
            Self::IkoreBrand => "ikore-brand",
            Self::StatusSaved => "status-saved",
            Self::StatusLoading => "status-loading",
            Self::StatusIdle => "status-idle",
            Self::StatusAttention => "status-attention",
            Self::StatusError => "status-error",
            Self::InfoTip => "info-tip",
            Self::NavHome => "nav-home",
            Self::NavNewWork => "nav-new-work",
            Self::NavProjects => "nav-projects",
            Self::NavForge => "nav-forge",
            Self::NavPulsations => "nav-pulsations",
            Self::NavObservatory => "nav-observatory",
            Self::NavPipelines => "nav-pipelines",
            Self::NavLogs => "nav-logs",
            Self::NavLearning => "nav-learning",
            Self::NavChat => "nav-chat",
            Self::NavNotes => "nav-notes",
            Self::NavCanvas => "nav-canvas",
            Self::NavWorkspace => "nav-workspace",
            Self::NavRepo => "nav-repo",
            Self::NavBranch => "nav-branch",
            Self::NavSettings => "nav-settings",
            Self::HeaderHealth => "header-health",
            Self::HeaderPalette => "header-palette",
            Self::HeaderBell => "header-bell",
            Self::PanelClose => "panel-close",
            Self::PanelOpen => "panel-open",
            Self::ActionPlay => "action-play",
            Self::AgentsGhost => "agents-ghost",
            Self::AgentsTerminal => "agents-terminal",
            Self::AgentsApi => "agents-api",
            Self::AgentsWand => "agents-wand",
            Self::AgentsOracle => "agents-oracle",
        }
    }

    pub(crate) const fn frame_count(self) -> usize {
        match self {
            Self::StatusAttention => 14,
            _ => 16,
        }
    }

    /// Keyframe displayed while idle/settled. `StatusSaved` rests on its completed final frame.
    pub(crate) const fn rest_frame(self) -> usize {
        match self {
            Self::StatusSaved => 15,
            _ => 0,
        }
    }

    pub(crate) fn frame_path(self, frame: usize) -> SharedString {
        let clamped = frame.min(self.frame_count().saturating_sub(1));
        SharedString::from(format!("anim/{}/f{clamped:02}.svg", self.slug()))
    }

    pub(crate) const fn default_duration(self) -> Duration {
        match self {
            Self::StatusLoading => Duration::from_millis(1_200),
            Self::IkoreBrand => Duration::from_millis(1_400),
            Self::StatusAttention => Duration::from_millis(520),
            Self::AgentsApi => Duration::from_millis(740),
            Self::AgentsTerminal => Duration::from_millis(700),
            Self::NavChat | Self::NavNotes | Self::StatusIdle => Duration::from_millis(680),
            Self::AgentsGhost | Self::AgentsWand => Duration::from_millis(660),
            Self::NavForge | Self::NavObservatory | Self::NavPipelines | Self::NavLearning => {
                Duration::from_millis(540)
            }
            Self::HeaderPalette | Self::HeaderBell | Self::PanelClose | Self::PanelOpen => {
                Duration::from_millis(480)
            }
            Self::ActionPlay | Self::NavRepo | Self::NavBranch | Self::NavSettings => {
                Duration::from_millis(500)
            }
            _ => Duration::from_millis(560),
        }
    }

    pub(crate) const fn click_effect(self) -> ClickEffect {
        match self {
            Self::NavForge => ClickEffect::StrikeConfirm,
            Self::NavSettings | Self::NavObservatory | Self::NavNewWork => ClickEffect::TwistSnap,
            Self::HeaderBell | Self::StatusAttention | Self::InfoTip => ClickEffect::RingConfirm,
            Self::ActionPlay | Self::PanelOpen | Self::NavBranch => ClickEffect::NudgeRight,
            Self::NavPulsations | Self::HeaderHealth | Self::NavPipelines => {
                ClickEffect::PulseRipple
            }
            _ => ClickEffect::TactilePop,
        }
    }
}

/// GPU-native transformation animations applied to static SVGs on hover.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GpuEffect {
    HammerStrike,
    VaultSpin,
    GearRotate,
    BellRing,
    SpinFull,
    SubtleLift,
    PulseScale,
    NudgeRight,
}

impl GpuEffect {
    pub(crate) const fn duration(self) -> Duration {
        match self {
            Self::HammerStrike => Duration::from_millis(520),
            Self::VaultSpin => Duration::from_millis(540),
            Self::GearRotate => Duration::from_millis(500),
            Self::BellRing => Duration::from_millis(560),
            Self::SpinFull => Duration::from_millis(640),
            Self::SubtleLift => Duration::from_millis(320),
            Self::PulseScale => Duration::from_millis(360),
            Self::NudgeRight => Duration::from_millis(320),
        }
    }

    /// Relative pivot `(x, y)` in `[0.0, 1.0]` inside the icon bounds.
    const fn pivot(self) -> (f32, f32) {
        match self {
            Self::HammerStrike => (0.30, 0.80),
            Self::BellRing => (0.50, 0.15),
            _ => (0.50, 0.50),
        }
    }

    fn matrix(self, bounds: Bounds<Pixels>, scale_factor: f32, t: f32) -> TransformationMatrix {
        let t = t.clamp(0.0, 1.0);
        let (angle_deg, scale, dx_px, dy_px) = match self {
            Self::HammerStrike => {
                let deg = if t < 0.30 {
                    lerp(0.0, -28.0, ease_in_out(t / 0.30))
                } else if t < 0.60 {
                    lerp(-28.0, 18.0, ease_in_out((t - 0.30) / 0.30))
                } else if t < 0.80 {
                    lerp(18.0, -6.0, ease_in_out((t - 0.60) / 0.20))
                } else {
                    lerp(-6.0, 0.0, ease_in_out((t - 0.80) / 0.20))
                };
                (deg, 1.0, 0.0, 0.0)
            }
            Self::VaultSpin => {
                let deg = if t < 0.55 {
                    lerp(0.0, 90.0, ease_in_out(t / 0.55))
                } else {
                    lerp(90.0, 0.0, ease_in_out((t - 0.55) / 0.45))
                };
                let scale = 1.0 + 0.06 * (PI * t).sin();
                (deg, scale, 0.0, 0.0)
            }
            Self::GearRotate => {
                let eased = 1.0 - (1.0 - t).powi(5);
                // 6-fold tooth symmetry lands seamlessly back at rest.
                (120.0 * eased, 1.0, 0.0, 0.0)
            }
            Self::BellRing => {
                let deg = if t < 0.22 {
                    lerp(0.0, 16.0, ease_in_out(t / 0.22))
                } else if t < 0.46 {
                    lerp(16.0, -14.0, ease_in_out((t - 0.22) / 0.24))
                } else if t < 0.68 {
                    lerp(-14.0, 9.0, ease_in_out((t - 0.46) / 0.22))
                } else if t < 0.85 {
                    lerp(9.0, -5.0, ease_in_out((t - 0.68) / 0.17))
                } else {
                    lerp(-5.0, 0.0, ease_in_out((t - 0.85) / 0.15))
                };
                (deg, 1.0, 0.0, 0.0)
            }
            Self::SpinFull => (360.0 * ease_in_out(t), 1.0, 0.0, 0.0),
            Self::SubtleLift => {
                let wave = (PI * t).sin();
                (0.0, 1.0 + 0.05 * wave, 0.0, -1.6 * wave)
            }
            Self::PulseScale => {
                let wave = (PI * t).sin();
                (0.0, 1.0 + 0.12 * wave, 0.0, 0.0)
            }
            Self::NudgeRight => {
                let wave = (PI * t).sin();
                (0.0, 1.0 + 0.04 * wave, 2.0 * wave, 0.0)
            }
        };

        compose_transform(
            bounds,
            scale_factor,
            self.pivot(),
            angle_deg,
            scale,
            dx_px,
            dy_px,
        )
    }
}

/// Crisp tactile oneshot confirmation played when an interactive icon is clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ClickEffect {
    /// Clean spring press (`0.88 -> 1.08 -> 1.0`).
    TactilePop,
    /// Brief downward forge/confirm strike.
    StrikeConfirm,
    /// Quick 16° snap twist and settle.
    TwistSnap,
    /// Short alert/bell chime settle.
    RingConfirm,
    /// Forward horizontal pulse (`+2.2px -> 0`).
    NudgeRight,
    /// Energetic radial pulse (`0.9 -> 1.12 -> 1.0`).
    PulseRipple,
}

impl ClickEffect {
    pub(crate) const fn duration(self) -> Duration {
        match self {
            Self::TactilePop => Duration::from_millis(200),
            Self::StrikeConfirm => Duration::from_millis(240),
            Self::TwistSnap => Duration::from_millis(220),
            Self::RingConfirm => Duration::from_millis(240),
            Self::NudgeRight => Duration::from_millis(190),
            Self::PulseRipple => Duration::from_millis(220),
        }
    }

    pub(crate) fn matrix(
        self,
        bounds: Bounds<Pixels>,
        scale_factor: f32,
        t: f32,
    ) -> TransformationMatrix {
        let t = t.clamp(0.0, 1.0);
        if t <= 0.0 || t >= 1.0 {
            return TransformationMatrix::unit();
        }
        let (pivot, angle_deg, scale, dx_px, dy_px) = match self {
            Self::TactilePop => {
                let scale = if t < 0.35 {
                    lerp(1.0, 0.88, ease_in_out(t / 0.35))
                } else if t < 0.72 {
                    lerp(0.88, 1.08, ease_in_out((t - 0.35) / 0.37))
                } else {
                    lerp(1.08, 1.0, ease_in_out((t - 0.72) / 0.28))
                };
                ((0.50, 0.50), 0.0, scale, 0.0, 0.0)
            }
            Self::StrikeConfirm => {
                let (deg, scale) = if t < 0.40 {
                    (
                        lerp(0.0, 18.0, ease_in_out(t / 0.40)),
                        lerp(1.0, 0.92, t / 0.40),
                    )
                } else {
                    (
                        lerp(18.0, 0.0, ease_in_out((t - 0.40) / 0.60)),
                        lerp(0.92, 1.0, (t - 0.40) / 0.60),
                    )
                };
                ((0.35, 0.75), deg, scale, 0.0, 0.0)
            }
            Self::TwistSnap => {
                let deg = if t < 0.45 {
                    lerp(0.0, 22.0, ease_in_out(t / 0.45))
                } else {
                    lerp(22.0, 0.0, ease_in_out((t - 0.45) / 0.55))
                };
                let scale = 1.0 - 0.08 * (PI * t).sin();
                ((0.50, 0.50), deg, scale, 0.0, 0.0)
            }
            Self::RingConfirm => {
                let deg = 12.0 * (2.0 * PI * t).sin() * (1.0 - t);
                let scale = 1.0 + 0.06 * (PI * t).sin();
                ((0.50, 0.18), deg, scale, 0.0, 0.0)
            }
            Self::NudgeRight => {
                let wave = (PI * t).sin();
                ((0.50, 0.50), 0.0, 1.0 - 0.05 * wave, 2.2 * wave, 0.0)
            }
            Self::PulseRipple => {
                let scale = if t < 0.30 {
                    lerp(1.0, 0.90, ease_in_out(t / 0.30))
                } else if t < 0.65 {
                    lerp(0.90, 1.12, ease_in_out((t - 0.30) / 0.35))
                } else {
                    lerp(1.12, 1.0, ease_in_out((t - 0.65) / 0.35))
                };
                ((0.50, 0.50), 0.0, scale, 0.0, 0.0)
            }
        };

        compose_transform(bounds, scale_factor, pivot, angle_deg, scale, dx_px, dy_px)
    }
}

fn compose_transform(
    bounds: Bounds<Pixels>,
    scale_factor: f32,
    (px_rel, py_rel): (f32, f32),
    angle_deg: f32,
    scale: f32,
    dx_px: f32,
    dy_px: f32,
) -> TransformationMatrix {
    let pivot = point(
        bounds.origin.x + bounds.size.width * px_rel,
        bounds.origin.y + bounds.size.height * py_rel,
    );
    let pivot_scaled = pivot.scale(scale_factor);
    let neg_pivot = point(-pivot.x, -pivot.y).scale(scale_factor);
    let offset = point(px(dx_px), px(dy_px)).scale(scale_factor);

    TransformationMatrix::unit()
        .translate(point(pivot_scaled.x + offset.x, pivot_scaled.y + offset.y))
        .rotate(radians(angle_deg.to_radians()))
        .scale(size(scale, scale))
        .translate(neg_pivot)
}

/// Source specification for an animated icon (baked frame clip or GPU transform on a static SVG).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum IconHoverSpec {
    Clip(AnimClip),
    Gpu { icon: Icon, effect: GpuEffect },
}

impl IconHoverSpec {
    pub(crate) const fn click_effect(self) -> ClickEffect {
        match self {
            Self::Clip(clip) => clip.click_effect(),
            Self::Gpu { icon, .. } => click_effect_for_icon(icon),
        }
    }
}

/// Maps every interactive [`Icon`] to its dedicated tactile click confirmation animation.
pub(crate) const fn click_effect_for_icon(icon: Icon) -> ClickEffect {
    match icon {
        Icon::Hammer => ClickEffect::StrikeConfirm,
        Icon::Settings | Icon::Vault | Icon::RotateCw | Icon::Sun | Icon::Moon => {
            ClickEffect::TwistSnap
        }
        Icon::Bell | Icon::TriangleAlert | Icon::Info => ClickEffect::RingConfirm,
        Icon::Play | Icon::Send | Icon::ArrowRight | Icon::ChevronRight | Icon::PanelRightOpen => {
            ClickEffect::NudgeRight
        }
        Icon::Activity | Icon::HeartPulse | Icon::Workflow | Icon::Zap | Icon::Sparkles => {
            ClickEffect::PulseRipple
        }
        _ => ClickEffect::TactilePop,
    }
}

/// Maps static [`Icon`] glyphs to their signature hover animation.
pub(crate) const fn hover_spec(icon: Icon) -> Option<IconHoverSpec> {
    match icon {
        Icon::House => Some(IconHoverSpec::Clip(AnimClip::NavHome)),
        Icon::Plus => Some(IconHoverSpec::Clip(AnimClip::NavNewWork)),
        Icon::Folder | Icon::FolderOpen => Some(IconHoverSpec::Clip(AnimClip::NavProjects)),
        Icon::Hammer => Some(IconHoverSpec::Clip(AnimClip::NavForge)),
        Icon::Activity => Some(IconHoverSpec::Clip(AnimClip::NavPulsations)),
        Icon::Vault => Some(IconHoverSpec::Clip(AnimClip::NavObservatory)),
        Icon::Workflow => Some(IconHoverSpec::Clip(AnimClip::NavPipelines)),
        Icon::ScrollText => Some(IconHoverSpec::Clip(AnimClip::NavLogs)),
        Icon::BookOpen => Some(IconHoverSpec::Clip(AnimClip::NavLearning)),
        Icon::MessageSquare => Some(IconHoverSpec::Clip(AnimClip::NavChat)),
        Icon::NotebookPen => Some(IconHoverSpec::Clip(AnimClip::NavNotes)),
        Icon::Network => Some(IconHoverSpec::Clip(AnimClip::NavCanvas)),
        Icon::Repo => Some(IconHoverSpec::Clip(AnimClip::NavRepo)),
        Icon::GitBranch => Some(IconHoverSpec::Clip(AnimClip::NavBranch)),
        Icon::Settings => Some(IconHoverSpec::Clip(AnimClip::NavSettings)),
        Icon::Command => Some(IconHoverSpec::Clip(AnimClip::HeaderPalette)),
        Icon::Bell => Some(IconHoverSpec::Clip(AnimClip::HeaderBell)),
        Icon::PanelRightClose => Some(IconHoverSpec::Clip(AnimClip::PanelClose)),
        Icon::PanelRightOpen => Some(IconHoverSpec::Clip(AnimClip::PanelOpen)),
        Icon::Play => Some(IconHoverSpec::Clip(AnimClip::ActionPlay)),
        Icon::Terminal => Some(IconHoverSpec::Clip(AnimClip::AgentsTerminal)),
        Icon::Info => Some(IconHoverSpec::Clip(AnimClip::InfoTip)),
        Icon::Bot => Some(IconHoverSpec::Clip(AnimClip::AgentsGhost)),
        Icon::RotateCw | Icon::Loop => Some(IconHoverSpec::Gpu {
            icon,
            effect: GpuEffect::SpinFull,
        }),
        Icon::Sun | Icon::Moon => Some(IconHoverSpec::Gpu {
            icon,
            effect: GpuEffect::GearRotate,
        }),
        Icon::ArrowRight | Icon::ChevronRight | Icon::Send => Some(IconHoverSpec::Gpu {
            icon,
            effect: GpuEffect::NudgeRight,
        }),
        Icon::Search | Icon::Sparkles | Icon::Zap | Icon::HeartPulse | Icon::Check => {
            Some(IconHoverSpec::Gpu {
                icon,
                effect: GpuEffect::PulseScale,
            })
        }
        _ => None,
    }
}

/// Guaranteed hover specification for any interactive icon button, falling back to a crisp
/// subtle lift when an icon has no specialized keyframe clip.
pub(crate) const fn interactive_hover_spec(icon: Icon) -> IconHoverSpec {
    match hover_spec(icon) {
        Some(spec) => spec,
        None => IconHoverSpec::Gpu {
            icon,
            effect: GpuEffect::SubtleLift,
        },
    }
}

/// Playback mode for [`AnimatedIcon`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayMode {
    /// Plays once (`0.0 -> 1.0`) when hovered or focused, then rests on the clip's idle frame.
    HoverOneshot,
    /// Loops continuously while mounted (restricted to genuinely active/loading work).
    Loop,
    /// Rests on the completed frame; replays once whenever `key` changes or when hovered.
    RevealOnKey { key: u64 },
}

#[derive(Clone)]
struct AnimState {
    was_hovered: bool,
    was_focused: bool,
    started_at: Option<Instant>,
    click_started_at: Rc<Cell<Option<Instant>>>,
    last_key: Option<u64>,
    last_click_key: Option<u64>,
}

impl Default for AnimState {
    fn default() -> Self {
        Self {
            was_hovered: false,
            was_focused: false,
            started_at: None,
            click_started_at: Rc::new(Cell::new(None)),
            last_key: None,
            last_click_key: None,
        }
    }
}

/// GPUI `Element` rendering a monochrome vector icon with baked keyframes, GPU hover motion,
/// and tactile click confirmation.
pub(crate) struct AnimatedIcon {
    id: ElementId,
    spec: IconHoverSpec,
    mode: PlayMode,
    duration: Duration,
    click_effect: Option<ClickEffect>,
    click_key: Option<u64>,
    focused: bool,
    size: Pixels,
    hover_pad: Pixels,
    color: gpui::Rgba,
}

impl AnimatedIcon {
    pub(crate) fn clip(
        id: impl Into<SharedString>,
        clip: AnimClip,
        mode: PlayMode,
        size: Pixels,
        color: gpui::Rgba,
    ) -> Self {
        Self {
            id: ElementId::Name(id.into()),
            spec: IconHoverSpec::Clip(clip),
            mode,
            duration: clip.default_duration(),
            click_effect: Some(clip.click_effect()),
            click_key: None,
            focused: false,
            size,
            hover_pad: px(0.0),
            color,
        }
    }

    pub(crate) fn from_spec(
        id: impl Into<SharedString>,
        spec: IconHoverSpec,
        mode: PlayMode,
        size: Pixels,
        color: gpui::Rgba,
    ) -> Self {
        let duration = match spec {
            IconHoverSpec::Clip(clip) => clip.default_duration(),
            IconHoverSpec::Gpu { effect, .. } => effect.duration(),
        };
        Self {
            id: ElementId::Name(id.into()),
            spec,
            mode,
            duration,
            click_effect: Some(spec.click_effect()),
            click_key: None,
            focused: false,
            size,
            hover_pad: px(0.0),
            color,
        }
    }

    pub(crate) fn interactive(
        id: impl Into<SharedString>,
        icon: Icon,
        size: Pixels,
        color: gpui::Rgba,
    ) -> Self {
        Self::from_spec(
            id,
            interactive_hover_spec(icon),
            PlayMode::HoverOneshot,
            size,
            color,
        )
    }

    pub(crate) fn hover_pad(mut self, pad: Pixels) -> Self {
        self.hover_pad = pad;
        self
    }

    #[allow(dead_code)]
    pub(crate) fn with_click_effect(mut self, effect: Option<ClickEffect>) -> Self {
        self.click_effect = effect;
        self
    }

    #[allow(dead_code)]
    pub(crate) fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    #[allow(dead_code)]
    pub(crate) fn trigger_click(mut self, key: u64) -> Self {
        self.click_key = Some(key);
        self
    }

    fn is_interactive_hitbox(&self) -> bool {
        !matches!(self.mode, PlayMode::Loop) || self.click_effect.is_some()
    }

    fn paint_frame(
        &self,
        bounds: Bounds<Pixels>,
        progress: Option<f32>,
        click_progress: Option<f32>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (path, base_matrix) = match self.spec {
            IconHoverSpec::Clip(clip) => {
                let frame = match progress {
                    Some(t) => {
                        let count = clip.frame_count();
                        let idx = (t.clamp(0.0, 0.999_99) * count as f32).floor() as usize;
                        idx.min(count.saturating_sub(1))
                    }
                    None => clip.rest_frame(),
                };
                (clip.frame_path(frame), TransformationMatrix::unit())
            }
            IconHoverSpec::Gpu { icon, effect } => {
                let matrix = match progress {
                    Some(t) => effect.matrix(bounds, window.scale_factor(), t),
                    None => TransformationMatrix::unit(),
                };
                (SharedString::from(icon.path()), matrix)
            }
        };

        let matrix = match (self.click_effect, click_progress) {
            (Some(effect), Some(ct)) => {
                let click_matrix = effect.matrix(bounds, window.scale_factor(), ct);
                if progress.is_some() && matches!(self.spec, IconHoverSpec::Gpu { .. }) {
                    // Combine hover matrix and click matrix cleanly by prioritizing click pulse.
                    click_matrix
                } else {
                    let _ = base_matrix;
                    click_matrix
                }
            }
            _ => base_matrix,
        };

        let _ = window.paint_svg(bounds, path, matrix, self.color.into(), cx);
    }
}

impl IntoElement for AnimatedIcon {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for AnimatedIcon {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = Style {
            size: size(self.size.into(), self.size.into()),
            flex_shrink: 0.0,
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        if self.is_interactive_hitbox() {
            let hit_bounds = if self.hover_pad > px(0.0) {
                bounds.dilate(self.hover_pad)
            } else {
                bounds
            };
            Some(window.insert_hitbox(hit_bounds, HitboxBehavior::Normal))
        } else {
            None
        }
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(global_id) = global_id else {
            self.paint_frame(bounds, None, None, window, cx);
            return;
        };

        if crate::motion::reduced_motion() {
            window.with_element_state::<AnimState, _>(global_id, |state, _| {
                let mut state = state.unwrap_or_default();
                state.started_at = None;
                state.click_started_at.set(None);
                state.was_focused = self.focused;
                if let PlayMode::RevealOnKey { key } = self.mode {
                    state.last_key = Some(key);
                } else {
                    state.last_key = Some(0);
                }
                if let Some(ck) = self.click_key {
                    state.last_click_key = Some(ck);
                }
                ((), state)
            });
            self.paint_frame(bounds, None, None, window, cx);
            return;
        }

        let hovered = hitbox.as_ref().is_some_and(|hb| hb.is_hovered(window));
        let now = Instant::now();
        let duration_secs = self.duration.as_secs_f32().max(0.05);
        let click_duration_secs = self
            .click_effect
            .map_or(0.20, |e| e.duration().as_secs_f32().max(0.05));

        let (progress, click_progress, prev_hovered, click_slot) = window
            .with_element_state::<AnimState, _>(global_id, |state, window| {
                let mut state = state.unwrap_or_default();
                let prev_hovered = state.was_hovered;
                let newly_focused = self.focused && !state.was_focused;
                state.was_focused = self.focused;

                if let Some(ck) = self.click_key {
                    if let Some(prev_ck) = state.last_click_key
                        && prev_ck != ck
                    {
                        state.click_started_at.set(Some(now));
                    }
                    state.last_click_key = Some(ck);
                }

                let mut needs_frame = false;
                let frac = match self.mode {
                    PlayMode::Loop => {
                        let started = *state.started_at.get_or_insert(now);
                        state.last_key = Some(0);
                        needs_frame = true;
                        Some((now.duration_since(started).as_secs_f32() / duration_secs) % 1.0)
                    }
                    PlayMode::HoverOneshot => {
                        state.last_key = Some(0);
                        if (hovered && !prev_hovered) || newly_focused {
                            state.started_at = Some(now);
                        }
                        state.was_hovered = hovered;
                        if let Some(started) = state.started_at {
                            let f = now.duration_since(started).as_secs_f32() / duration_secs;
                            if f < 1.0 {
                                needs_frame = true;
                                Some(f)
                            } else {
                                state.started_at = None;
                                None
                            }
                        } else {
                            None
                        }
                    }
                    PlayMode::RevealOnKey { key } => {
                        if let Some(prev) = state.last_key
                            && prev != key
                        {
                            state.started_at = Some(now);
                        }
                        state.last_key = Some(key);
                        if (hovered && !prev_hovered) || newly_focused {
                            state.started_at = Some(now);
                        }
                        state.was_hovered = hovered;
                        if let Some(started) = state.started_at {
                            let f = now.duration_since(started).as_secs_f32() / duration_secs;
                            if f < 1.0 {
                                needs_frame = true;
                                Some(f)
                            } else {
                                state.started_at = None;
                                None
                            }
                        } else {
                            None
                        }
                    }
                };

                let click_frac = if let Some(started) = state.click_started_at.get() {
                    let f = now.duration_since(started).as_secs_f32() / click_duration_secs;
                    if f < 1.0 {
                        needs_frame = true;
                        Some(f)
                    } else {
                        state.click_started_at.set(None);
                        None
                    }
                } else {
                    None
                };

                if needs_frame {
                    window.request_animation_frame();
                }

                let click_slot = Rc::clone(&state.click_started_at);
                ((frac, click_frac, hovered, click_slot), state)
            });

        if let Some(hitbox) = hitbox.clone() {
            let move_hb = hitbox.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _cx| {
                if phase == DispatchPhase::Bubble && move_hb.is_hovered(window) != prev_hovered {
                    window.refresh();
                }
            });

            if self.click_effect.is_some() {
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == gpui::MouseButton::Left
                        && hitbox.bounds.contains(&event.position)
                        && !crate::motion::reduced_motion()
                    {
                        click_slot.set(Some(Instant::now()));
                        // `paint` requests the animation frame once this refresh runs;
                        // GPUI forbids calling `request_animation_frame` outside prepaint/paint.
                        window.refresh();
                    }
                });
            }
        }

        self.paint_frame(bounds, progress, click_progress, window, cx);
    }
}

/// Semantic replacement for ordinary UI status dots (`widgets::status_dot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusGlyph {
    Brand { busy: bool },
    Saved { key: u64 },
    Success,
    Loading,
    Idle,
    Attention,
    Error,
}

pub(crate) fn status_glyph(
    id: impl Into<SharedString>,
    kind: StatusGlyph,
    size: Pixels,
    color: gpui::Rgba,
) -> AnyElement {
    let (clip, mode, pad) = match kind {
        StatusGlyph::Brand { busy: true } => (AnimClip::IkoreBrand, PlayMode::Loop, px(4.0)),
        StatusGlyph::Brand { busy: false } => {
            (AnimClip::IkoreBrand, PlayMode::HoverOneshot, px(6.0))
        }
        StatusGlyph::Saved { key } => (
            AnimClip::StatusSaved,
            PlayMode::RevealOnKey { key: key | 1 },
            px(4.0),
        ),
        StatusGlyph::Success => (AnimClip::StatusSaved, PlayMode::HoverOneshot, px(4.0)),
        StatusGlyph::Loading => (AnimClip::StatusLoading, PlayMode::Loop, px(0.0)),
        StatusGlyph::Idle => (AnimClip::StatusIdle, PlayMode::HoverOneshot, px(4.0)),
        StatusGlyph::Attention => (AnimClip::StatusAttention, PlayMode::HoverOneshot, px(4.0)),
        StatusGlyph::Error => (AnimClip::StatusError, PlayMode::HoverOneshot, px(4.0)),
    };
    AnimatedIcon::clip(id, clip, mode, size, color)
        .hover_pad(pad)
        .with_click_effect(None)
        .into_any_element()
}

pub(crate) fn status_glyph_for_tone(
    id: impl Into<SharedString>,
    tone: StatusTone,
    size: Pixels,
    color: gpui::Rgba,
) -> AnyElement {
    let kind = match tone {
        StatusTone::Active => StatusGlyph::Loading,
        StatusTone::Attention => StatusGlyph::Attention,
        StatusTone::Failure => StatusGlyph::Error,
        StatusTone::Success => StatusGlyph::Success,
        StatusTone::Idle => StatusGlyph::Idle,
    };
    status_glyph(id, kind, size, color)
}

/// Derives the status-bar glyph and colour from the live `AppModel` status string.
pub(crate) fn status_bar_glyph(status: &str, needs_resync: bool) -> (StatusGlyph, gpui::Rgba) {
    let lower = status.to_ascii_lowercase();
    if needs_resync
        || lower.contains("failed")
        || lower.contains("error")
        || lower.contains("gap detected")
        || lower.contains("delayed")
        || lower.contains("conflict")
        || lower.contains("unavailable")
    {
        return (StatusGlyph::Error, theme::danger());
    }

    if status.ends_with('…')
        || status.ends_with("...")
        || lower.contains("restoring")
        || lower.contains("saving")
        || lower.contains("applying")
        || lower.contains("opening")
        || lower.contains("granting")
        || lower.contains("reloading")
        || lower.contains("refreshing")
        || lower.contains("waiting")
    {
        return (StatusGlyph::Loading, theme::running());
    }

    if lower.contains("saved")
        || lower.contains("applied")
        || lower.contains("granted")
        || lower.contains("reloaded")
        || lower.contains("resynchronized")
        || lower.contains("copied")
    {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        status.hash(&mut hasher);
        return (
            StatusGlyph::Saved {
                key: hasher.finish() | 1,
            },
            theme::success(),
        );
    }

    (StatusGlyph::Success, theme::success())
}

fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_specs_cover_all_v4_navigation_header_and_panel_icons() {
        assert_eq!(
            hover_spec(Icon::House),
            Some(IconHoverSpec::Clip(AnimClip::NavHome))
        );
        assert_eq!(
            hover_spec(Icon::Hammer),
            Some(IconHoverSpec::Clip(AnimClip::NavForge))
        );
        assert_eq!(
            hover_spec(Icon::Vault),
            Some(IconHoverSpec::Clip(AnimClip::NavObservatory))
        );
        assert_eq!(
            hover_spec(Icon::Workflow),
            Some(IconHoverSpec::Clip(AnimClip::NavPipelines))
        );
        assert_eq!(
            hover_spec(Icon::BookOpen),
            Some(IconHoverSpec::Clip(AnimClip::NavLearning))
        );
        assert_eq!(
            hover_spec(Icon::Command),
            Some(IconHoverSpec::Clip(AnimClip::HeaderPalette))
        );
        assert_eq!(
            hover_spec(Icon::Bell),
            Some(IconHoverSpec::Clip(AnimClip::HeaderBell))
        );
        assert_eq!(
            hover_spec(Icon::PanelRightClose),
            Some(IconHoverSpec::Clip(AnimClip::PanelClose))
        );
        assert_eq!(
            hover_spec(Icon::PanelRightOpen),
            Some(IconHoverSpec::Clip(AnimClip::PanelOpen))
        );
        assert_eq!(
            hover_spec(Icon::Settings),
            Some(IconHoverSpec::Clip(AnimClip::NavSettings))
        );
        assert_eq!(
            hover_spec(Icon::Play),
            Some(IconHoverSpec::Clip(AnimClip::ActionPlay))
        );
        assert_eq!(
            hover_spec(Icon::Info),
            Some(IconHoverSpec::Clip(AnimClip::InfoTip))
        );
        assert_eq!(
            hover_spec(Icon::Bot),
            Some(IconHoverSpec::Clip(AnimClip::AgentsGhost))
        );
        // Every icon receives a guaranteed interactive fallback spec.
        for icon in Icon::ALL {
            let _ = interactive_hover_spec(icon);
            let _ = click_effect_for_icon(icon);
        }
    }

    #[test]
    fn click_effects_settle_at_identity_and_have_non_trivial_midframe() {
        let bounds = Bounds {
            origin: point(px(10.0), px(10.0)),
            size: size(px(18.0), px(18.0)),
        };
        let effects = [
            ClickEffect::TactilePop,
            ClickEffect::StrikeConfirm,
            ClickEffect::TwistSnap,
            ClickEffect::RingConfirm,
            ClickEffect::NudgeRight,
            ClickEffect::PulseRipple,
        ];
        for effect in effects {
            let start = effect.matrix(bounds, 1.0, 0.0);
            let end = effect.matrix(bounds, 1.0, 1.0);
            assert_eq!(start, TransformationMatrix::unit(), "{effect:?} start");
            assert_eq!(end, TransformationMatrix::unit(), "{effect:?} end");
            let mid = effect.matrix(bounds, 1.0, 0.25);
            assert_ne!(
                mid,
                TransformationMatrix::unit(),
                "{effect:?} should animate at t=0.25"
            );
        }
    }

    #[test]
    fn status_bar_glyph_distinguishes_error_loading_saved_and_ready() {
        assert_eq!(
            status_bar_glyph("Session saved", true).0,
            StatusGlyph::Error
        );
        assert_eq!(
            status_bar_glyph("Failed to restore session", false).0,
            StatusGlyph::Error
        );
        assert_eq!(
            status_bar_glyph("Restoring persisted session…", false).0,
            StatusGlyph::Loading
        );
        assert_eq!(
            status_bar_glyph("Applying HITL decision…", false).0,
            StatusGlyph::Loading
        );
        assert!(matches!(
            status_bar_glyph("Session saved", false).0,
            StatusGlyph::Saved { .. }
        ));
        assert!(matches!(
            status_bar_glyph("File saved: src/main.rs", false).0,
            StatusGlyph::Saved { .. }
        ));
        assert_eq!(
            status_bar_glyph("Ready — select a workspace", false).0,
            StatusGlyph::Success
        );
    }

    #[test]
    fn gear_rotation_settles_on_6_tooth_symmetry_and_frame_paths_clamp() {
        assert_eq!(
            AnimClip::StatusAttention.frame_path(999),
            SharedString::from("anim/status-attention/f13.svg")
        );
        assert_eq!(AnimClip::StatusSaved.rest_frame(), 15);
        assert_eq!(AnimClip::StatusIdle.rest_frame(), 0);
        let m = GpuEffect::GearRotate.matrix(
            Bounds {
                origin: point(px(0.0), px(0.0)),
                size: size(px(18.0), px(18.0)),
            },
            1.0,
            1.0,
        );
        // cos(120 deg) = -0.5, sin(120 deg) = 0.8660254
        assert!((m.rotation_scale[0][0] - (-0.5)).abs() < 1e-4);
    }

    struct ClickAnimHarness {
        icon: Icon,
    }

    impl gpui::Render for ClickAnimHarness {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            use gpui::prelude::*;
            gpui::div()
                .p_4()
                .child(gpui::div().debug_selector(|| "anim-host".into()).child(
                    AnimatedIcon::interactive(
                        "test-click-anim",
                        self.icon,
                        px(18.0),
                        theme::text(),
                    ),
                ))
        }
    }

    #[gpui::test]
    fn animated_icon_handles_click_and_reduced_motion_cleanly(cx: &mut gpui::TestAppContext) {
        let _guard = crate::motion::MotionTestGuard::new();
        crate::motion::set_qa_motion_override(Some(false));
        let (_, visual) = cx.add_window_view(|_, _| ClickAnimHarness { icon: Icon::Hammer });
        let bounds = visual.debug_bounds("anim-host").unwrap();
        visual.simulate_mouse_down(
            bounds.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        visual.run_until_parked();

        // Reduced motion must suppress animations and still paint cleanly.
        crate::motion::set_qa_motion_override(Some(true));
        visual.simulate_mouse_down(
            bounds.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        visual.run_until_parked();
    }
}
