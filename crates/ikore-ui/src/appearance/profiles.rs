//! The catalogue: what each profile decides, whole, and which one the app draws with.
//!
//! A screen asks `theme` for a role and never names a profile. A [`Look`] is a profile in a mode;
//! whatever draws a look that is not in use, such as the preview in Settings, takes it as an
//! argument.

use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{BoxShadow, Rgba, point, px, rgb, rgba};
use ikore_core::llm::AgentRole;

use super::palettes;
use super::typography::{self, Typography};
use crate::icons::Icon;
use crate::theme::ThemeMode;

/// A colour that says something, as a mark (a dot, a line, an icon) and as words. Words need more
/// contrast, and one ink for both would turn the orange of a decision into the red of a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ink {
    pub(crate) mark: u32,
    pub(crate) word: u32,
}

pub(super) const fn ink(mark: u32, word: u32) -> Ink {
    Ink { mark, word }
}

/// What the tokens of a source are written in. Punctuation is `muted` and a comment `subtle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CodeInks {
    pub(crate) keyword: u32,
    pub(crate) kind: u32,
    pub(crate) text: u32,
    pub(crate) number: u32,
    pub(crate) function: u32,
    pub(crate) property: u32,
    pub(crate) attribute: u32,
    pub(crate) removed: u32,
}

/// Every colour of a profile in one mode. Without one of them it does not compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Palette {
    pub(crate) canvas: u32,
    pub(crate) bg: u32,
    pub(crate) surface: u32,
    pub(crate) raised: u32,
    pub(crate) hover: u32,
    /// The top of what floats, which darkens into `raised`.
    pub(crate) lit: u32,
    pub(crate) text: u32,
    pub(crate) muted: u32,
    pub(crate) subtle: u32,
    pub(crate) divider: u32,
    /// The contour of a control.
    pub(crate) outline: u32,
    pub(crate) accent: u32,
    pub(crate) accent_hover: u32,
    pub(crate) on_accent: u32,
    /// The chosen row of a list.
    pub(crate) accent_soft: u32,
    pub(crate) running: u32,
    pub(crate) running_soft: u32,
    pub(crate) success: u32,
    pub(crate) success_soft: u32,
    pub(crate) danger: u32,
    pub(crate) danger_soft: u32,
    pub(crate) needs: Ink,
    pub(crate) warning: Ink,
    pub(crate) amber: Ink,
    pub(crate) purple: Ink,
    pub(crate) needs_soft: u32,
    pub(crate) warning_soft: u32,
    pub(crate) purple_soft: u32,
    pub(crate) gray: u32,
    pub(crate) edge: u32,
    pub(crate) grid: u32,
    /// Behind the open screen in the rail, and behind a quota ring under the pointer.
    pub(crate) marker: u32,
    /// A line that came in and one that went out, in a diff.
    pub(crate) added: u32,
    pub(crate) removed: u32,
    /// Words chosen inside a source.
    pub(crate) picked: u32,
    /// Mark, words and soft ground of each agent, in the order of [`agent_place`].
    pub(crate) agents: [(u32, u32, u32); 11],
    pub(crate) code: CodeInks,
}

/// Where the colours of an agent are in [`Palette::agents`]. A retired role has the last ones, so
/// an old run stays legible.
pub(crate) const fn agent_place(role: AgentRole) -> usize {
    match role {
        AgentRole::IntakeRouter => 0,
        AgentRole::TaskSpecifier => 1,
        AgentRole::ContractAgent => 2,
        AgentRole::BackendAgent => 3,
        AgentRole::TestAgent => 4,
        AgentRole::Integrator => 5,
        AgentRole::LearningAgent => 6,
        AgentRole::FeatureAgent => 7,
        AgentRole::Visualizer => 8,
        AgentRole::NotesScribe => 9,
        _ => 10,
    }
}

/// A shadow straight below, in logical pixels, and how strong it is in each mode, in percent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shadow {
    pub(crate) y: f32,
    pub(crate) blur: f32,
    pub(crate) dark: u32,
    pub(crate) light: u32,
}

/// The form of a profile, in logical pixels. No size, line height or gap is here: a profile does
/// not move anything.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shape {
    pub(crate) control_radius: f32,
    pub(crate) card_radius: f32,
    pub(crate) divider: f32,
    /// How thick the contour of a control is. Past 1 px it is drawn by `geometry::outline`.
    pub(crate) outline: f32,
    pub(crate) card: Option<Shadow>,
    pub(crate) floating: Option<Shadow>,
}

impl Shape {
    /// Whether what floats is told apart by its edge, for want of a shadow that does it.
    fn is_flat(&self) -> bool {
        self.floating.is_none_or(|shadow| shadow.blur < 10.0)
    }
}

const fn shape(
    [control_radius, card_radius]: [f32; 2],
    [divider, outline]: [f32; 2],
    card: Option<Shadow>,
    floating: Option<Shadow>,
) -> Shape {
    Shape {
        control_radius,
        card_radius,
        divider,
        outline,
        card,
        floating,
    }
}

const fn shadow(y: f32, blur: f32, dark: u32, light: u32) -> Option<Shadow> {
    Some(Shadow {
        y,
        blur,
        dark,
        light,
    })
}

/// What a person chooses by its title: two typefaces, two palettes and one form.
#[derive(Debug)]
pub(crate) struct Profile {
    pub(crate) typography: &'static Typography,
    /// A change that can be seen makes a new version, so a saved choice says what it was.
    pub(crate) version: u32,
    pub(crate) icon: Icon,
    pub(crate) shape: Shape,
    pub(crate) dark: Palette,
    pub(crate) light: Palette,
}

impl Profile {
    /// What a saved choice names. The title and the place in the list may change; this may not.
    pub(crate) fn id(&self) -> &'static str {
        self.typography.id
    }

    pub(crate) fn title(&self) -> &'static str {
        self.typography.title
    }
}

const V4_SHAPE: Shape = shape(
    [6.0, 10.0],
    [1.0, 1.0],
    shadow(8.0, 28.0, 45, 14),
    shadow(18.0, 48.0, 50, 22),
);

/// The look of the v4: what the app draws with until every screen is ready for the profiles
/// (12H). It is not in the list.
pub(crate) static V4: Profile = Profile {
    typography: &typography::V4,
    version: 1,
    icon: Icon::HeartPulse,
    shape: V4_SHAPE,
    dark: palettes::V4_DARK,
    light: palettes::V4_LIGHT,
};

/// The six profiles, in the order of the list. The first is the default.
pub(crate) static PROFILES: [Profile; 6] = [
    Profile {
        typography: &typography::PROFILES[0],
        version: 1,
        icon: Icon::HeartPulse,
        shape: V4_SHAPE,
        dark: palettes::DEFAULT_DARK,
        light: palettes::DEFAULT_LIGHT,
    },
    Profile {
        typography: &typography::PROFILES[1],
        version: 1,
        icon: Icon::Nut,
        shape: shape(
            [2.0, 4.0],
            [1.0, 2.0],
            shadow(2.0, 4.0, 38, 14),
            shadow(4.0, 6.0, 43, 19),
        ),
        dark: palettes::INDUSTRIAL_DARK,
        light: palettes::INDUSTRIAL_LIGHT,
    },
    Profile {
        typography: &typography::PROFILES[2],
        version: 1,
        icon: Icon::Layers,
        shape: shape(
            [9.0, 14.0],
            [1.0, 1.0],
            shadow(12.0, 30.0, 42, 15),
            shadow(24.0, 45.0, 47, 20),
        ),
        dark: palettes::MODERN_DARK,
        light: palettes::MODERN_LIGHT,
    },
    Profile {
        typography: &typography::PROFILES[3],
        version: 1,
        icon: Icon::Guides,
        shape: shape([3.0, 5.0], [1.0, 1.0], None, None),
        dark: palettes::COMPACT_DARK,
        light: palettes::COMPACT_LIGHT,
    },
    Profile {
        typography: &typography::PROFILES[4],
        version: 1,
        icon: Icon::BookOpen,
        shape: shape(
            [12.0, 16.0],
            [1.0, 1.0],
            shadow(5.0, 16.0, 31, 11),
            shadow(10.0, 24.0, 36, 16),
        ),
        dark: palettes::COMFORTABLE_DARK,
        light: palettes::COMFORTABLE_LIGHT,
    },
    Profile {
        typography: &typography::PROFILES[5],
        version: 1,
        icon: Icon::Contrast,
        shape: shape([4.0, 6.0], [2.0, 2.0], None, None),
        dark: palettes::HIGH_CONTRAST_DARK,
        light: palettes::HIGH_CONTRAST_LIGHT,
    },
];

/// The profile a saved choice names. `None` for one that left the catalogue or a version this
/// build does not have.
pub(crate) fn find(id: &str, version: u32) -> Option<&'static Profile> {
    PROFILES
        .iter()
        .find(|profile| profile.id() == id && profile.version == version)
}

/// A profile in a mode, ready to be drawn.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Look {
    pub(crate) profile: &'static Profile,
    pub(crate) mode: ThemeMode,
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        self.profile.id() == other.profile.id()
            && self.profile.version == other.profile.version
            && self.mode == other.mode
    }
}

impl Look {
    /// Ikore Default in `mode`.
    pub(crate) fn standard(mode: ThemeMode) -> Self {
        Self {
            profile: &PROFILES[0],
            mode,
        }
    }

    pub(crate) fn in_mode(self, mode: ThemeMode) -> Self {
        Self { mode, ..self }
    }

    /// Its place among all the looks of its mode: 0 is the v4, `n` the profile `n - 1`.
    pub(crate) fn place(self) -> usize {
        PROFILES
            .iter()
            .position(|profile| profile.id() == self.profile.id())
            .map_or(0, |place| place + 1)
    }

    pub(crate) fn is_v4(self) -> bool {
        self.profile.id() == V4.id()
    }

    pub(crate) fn palette(self) -> &'static Palette {
        match self.mode {
            ThemeMode::Dark => &self.profile.dark,
            ThemeMode::Light => &self.profile.light,
        }
    }

    /// "Ikore Default · Dark".
    pub(crate) fn label(self) -> String {
        format!("{} \u{b7} {}", self.profile.title(), self.mode.label())
    }

    pub(crate) fn card_shadow(self) -> Vec<BoxShadow> {
        self.cast(self.profile.shape.card)
    }

    pub(crate) fn floating_shadow(self) -> Vec<BoxShadow> {
        self.cast(self.profile.shape.floating)
    }

    /// The edge of what opens over the screen.
    pub(crate) fn sheet_edge(self) -> Rgba {
        let palette = self.palette();
        let (divider, outline) = (rgb(palette.divider), rgb(palette.outline));
        if self.is_v4() {
            return match self.mode {
                ThemeMode::Dark => outline,
                ThemeMode::Light => crate::theme::mix(outline, divider, 0.5),
            };
        }
        if self.profile.shape.is_flat() {
            outline
        } else {
            divider
        }
    }

    fn cast(self, shadow: Option<Shadow>) -> Vec<BoxShadow> {
        let Some(shadow) = shadow else {
            return Vec::new();
        };
        let (ground, percent) = match self.mode {
            ThemeMode::Dark => (0x0000_0000, shadow.dark),
            ThemeMode::Light => (0x141e_2d00, shadow.light),
        };
        vec![BoxShadow {
            // To the nearest of 255, half up.
            color: rgba(ground | ((percent * 255 + 50) / 100)).into(),
            offset: point(px(0.0), px(shadow.y)),
            blur_radius: px(shadow.blur),
            spread_radius: px(0.0),
        }]
    }

    /// A state as the ink of small words over its own soft fill. A profile has an ink for that;
    /// the light v4 darkens the mark until it reads.
    pub(crate) fn words(self, mark: Rgba) -> Rgba {
        let palette = self.palette();
        if self.is_v4() {
            return match self.mode {
                ThemeMode::Dark => mark,
                ThemeMode::Light => crate::theme::mix(mark, rgb(palette.text), 0.7),
            };
        }
        let agents = palette
            .agents
            .iter()
            .map(|(mark, word, _)| ink(*mark, *word));
        [
            palette.needs,
            palette.warning,
            palette.amber,
            palette.purple,
        ]
        .into_iter()
        .chain(agents)
        .find(|ink| rgb(ink.mark) == mark)
        .map_or(mark, |ink| rgb(ink.word))
    }
}

/// The look in use: 0 is the v4, `n` the profile `n - 1`; the last bit is the mode.
#[cfg(not(test))]
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

// A test that changes the look keeps it to itself: others read it at the same time.
#[cfg(test)]
thread_local! {
    static ACTIVE: AtomicUsize = const { AtomicUsize::new(0) };
}

fn with_active<R>(read: impl FnOnce(&AtomicUsize) -> R) -> R {
    #[cfg(not(test))]
    return read(&ACTIVE);
    #[cfg(test)]
    ACTIVE.with(read)
}

pub(crate) fn active() -> Look {
    let value = with_active(|active| active.load(Ordering::Relaxed));
    Look {
        profile: match value >> 1 {
            0 => &V4,
            place => &PROFILES[place - 1],
        },
        mode: if value & 1 == 1 {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        },
    }
}

/// Everything drawn from now on uses `look`. Only `service` and the visual QA call it.
pub(crate) fn set_active(look: Look) {
    let value = (look.place() << 1) | usize::from(look.mode == ThemeMode::Light);
    with_active(|active| active.store(value, Ordering::Relaxed));
}
