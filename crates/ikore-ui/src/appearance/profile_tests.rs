//! The catalogue against the record of what was approved, and the v4 against what it was before
//! there was a catalogue.

use gpui::{px, rgb};
use ikore_core::llm::AgentRole;
use serde_json::Value;

use super::profiles::{self, Ink, Look, PROFILES, Palette, Shadow, V4, agent_place, find};
use crate::theme::{self, ThemeMode};

const MODES: [ThemeMode; 2] = [ThemeMode::Dark, ThemeMode::Light];

/// The colours of one profile and mode by the names of the record.
fn by_name(p: &Palette) -> Vec<(&'static str, u32)> {
    let Ink { mark, word } = p.needs;
    vec![
        ("canvas", p.canvas),
        ("surface", p.surface),
        ("raised", p.raised),
        ("text", p.text),
        ("muted", p.muted),
        ("run", p.running),
        ("ok", p.success),
        ("fail", p.danger),
        ("accent", p.accent),
        ("on", p.on_accent),
        ("line", p.divider),
        ("strong", p.outline),
        ("bg", p.bg),
        ("hover", p.hover),
        ("sel", p.accent_soft),
        ("lit", p.lit),
        ("marker", p.marker),
        ("add", p.added),
        ("del", p.removed),
        ("selText", p.picked),
        ("runSoft", p.running_soft),
        ("okSoft", p.success_soft),
        ("failSoft", p.danger_soft),
        ("subtle", p.subtle),
        ("gray", p.gray),
        ("edge", p.edge),
        ("grid", p.grid),
        ("needs", mark),
        ("needsSoft", p.needs_soft),
        ("needsInk", word),
        ("warn", p.warning.mark),
        ("warnSoft", p.warning_soft),
        ("warnInk", p.warning.word),
        ("amber", p.amber.mark),
        ("amberInk", p.amber.word),
        ("purple", p.purple.mark),
        ("purpleSoft", p.purple_soft),
        ("purpleInk", p.purple.word),
        ("hot", p.accent_hover),
    ]
}

fn hex(value: &Value) -> u32 {
    u32::from_str_radix(value.as_str().unwrap().trim_start_matches('#'), 16).unwrap()
}

#[test]
fn every_colour_is_the_approved_one() {
    let approved: Value = serde_json::from_str(include_str!("approved_colors.json")).unwrap();
    let agents = [
        "intake",
        "specifier",
        "contract",
        "backend",
        "test",
        "integrator",
        "learning",
        "feature",
        "visualizer",
        "scribe",
        "retired",
    ];
    assert_eq!(approved["profiles"].as_object().unwrap().len(), 6);
    for profile in &PROFILES {
        for mode in MODES {
            let of = |name: &str| format!("{} {} {name}", profile.id(), mode.id());
            let expected = &approved["profiles"][profile.id()][mode.id()];
            let palette = Look { profile, mode }.palette();
            let colors = by_name(palette);
            // All of the record, and nothing the record does not have.
            assert_eq!(expected.as_object().unwrap().len(), colors.len() + 1);
            for (name, color) in colors {
                assert_eq!(color, hex(&expected[name]), "{}", of(name));
            }
            for (place, name) in agents.into_iter().enumerate() {
                let (mark, word, soft) = palette.agents[place];
                let expected = &expected["agents"][name];
                let expected = [0, 1, 2].map(|at| hex(&expected[at]));
                assert_eq!([mark, word, soft], expected, "{}", of(name));
            }
            let high = if profile.id() == "high-contrast" {
                "High"
            } else {
                ""
            };
            let expected = &approved["code"][format!("{}{high}", mode.id())];
            let code = palette.code;
            for (name, color) in [
                ("keyword", code.keyword),
                ("type", code.kind),
                ("string", code.text),
                ("number", code.number),
                ("func", code.function),
                ("prop", code.property),
                ("attr", code.attribute),
                ("removed", code.removed),
            ] {
                assert_eq!(color, hex(&expected[name]), "{}", of(name));
            }
        }
        let strong = approved["weights"]["strong"][profile.id()].as_f64();
        assert_eq!(strong, Some(f64::from(profile.typography.strong.0)));
    }
}

#[test]
fn the_form_of_each_profile_is_the_approved_one() {
    // Title, icon, radius of control and card, divider and contour, then the shadow of a card and
    // of what floats: down, blur, percent in dark and in light (`4G`, 4.3 and 4.4).
    type Cast = Option<[f32; 4]>;
    let approved: [(&str, &str, [f32; 4], Cast, Cast); 6] = [
        (
            "Ikore Default",
            "icons/heart-pulse.svg",
            [6.0, 10.0, 1.0, 1.0],
            Some([8.0, 28.0, 45.0, 14.0]),
            Some([18.0, 48.0, 50.0, 22.0]),
        ),
        (
            "Industrial",
            "icons/nut.svg",
            [2.0, 4.0, 1.0, 2.0],
            Some([2.0, 4.0, 38.0, 14.0]),
            Some([4.0, 6.0, 43.0, 19.0]),
        ),
        (
            "Modern",
            "icons/layers.svg",
            [9.0, 14.0, 1.0, 1.0],
            Some([12.0, 30.0, 42.0, 15.0]),
            Some([24.0, 45.0, 47.0, 20.0]),
        ),
        (
            "Compact",
            "icons/guides.svg",
            [3.0, 5.0, 1.0, 1.0],
            None,
            None,
        ),
        (
            "Comfortable",
            "icons/book-open.svg",
            [12.0, 16.0, 1.0, 1.0],
            Some([5.0, 16.0, 31.0, 11.0]),
            Some([10.0, 24.0, 36.0, 16.0]),
        ),
        (
            "High Contrast",
            "icons/contrast.svg",
            [4.0, 6.0, 2.0, 2.0],
            None,
            None,
        ),
    ];
    for (profile, (title, icon, form, card, floating)) in PROFILES.iter().zip(approved) {
        let shape = profile.shape;
        let cast = |s: Option<Shadow>| s.map(|s| [s.y, s.blur, s.dark as f32, s.light as f32]);
        assert_eq!(profile.title(), title);
        assert_eq!(profile.icon.path(), icon);
        assert_eq!(
            [
                shape.control_radius,
                shape.card_radius,
                shape.divider,
                shape.outline
            ],
            form,
            "{title}"
        );
        assert_eq!(cast(shape.card), card, "{title}");
        assert_eq!(cast(shape.floating), floating, "{title}");
    }
}

#[test]
fn a_profile_is_found_by_its_name_and_version_alone() {
    for (place, profile) in PROFILES.iter().enumerate() {
        let id = profile.id();
        assert!(id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
        assert!(std::ptr::eq(find(id, profile.version).unwrap(), profile));
        assert!(find(id, profile.version + 1).is_none());
        assert!(find(id, 0).is_none());
        assert!(find(profile.title(), 1).is_none());
        // No two share a name, a title or an icon.
        for other in &PROFILES[place + 1..] {
            assert_ne!(id, other.id());
            assert_ne!(profile.title(), other.title());
            assert_ne!(profile.icon, other.icon);
        }
    }
    assert!(find(V4.id(), 1).is_none(), "the v4 is not a choice");
}

/// The twelve choices, from each to each of them.
#[test]
fn the_look_in_use_is_the_last_one_set_wherever_it_came_from() {
    let looks: Vec<Look> = PROFILES
        .iter()
        .flat_map(|profile| MODES.map(|mode| Look { profile, mode }))
        .collect();
    for &from in &looks {
        for &to in &looks {
            profiles::set_active(from);
            profiles::set_active(to);
            assert_eq!(profiles::active(), to);
            assert_eq!(theme::mode(), to.mode);
            assert_eq!(theme::canvas(), rgb(to.palette().canvas));
            assert_eq!(theme::needs(), rgb(to.palette().needs.mark));
            assert_eq!(theme::ui_font(), to.profile.typography.interface);
            assert_eq!(theme::code_font(), to.profile.typography.code);
            assert_eq!(theme::strong(), to.profile.typography.strong);
            assert_eq!(theme::card_shadow().is_empty(), to.card_shadow().is_empty());
        }
    }
}

/// The words of a decision, a notice and an agent take the ink that reads, and a state that has
/// one ink keeps it.
#[test]
fn a_mark_turns_into_the_ink_of_its_words() {
    let look = Look {
        profile: &PROFILES[1],
        mode: ThemeMode::Light,
    };
    let palette = look.palette();
    assert_eq!(look.words(rgb(palette.needs.mark)), rgb(0xa14600));
    assert_eq!(look.words(rgb(palette.agents[0].0)), rgb(0x0361b8));
    assert_eq!(look.words(rgb(palette.running)), rgb(palette.running));
}

/// What the app drew with before the catalogue, copied from it: the v4 did not change.
#[test]
fn the_v4_is_the_same_as_before_the_profiles() {
    let was = |dark: u32, light: u32| (dark, light);
    let now = |read: fn() -> gpui::Rgba| {
        let [dark, light] = MODES.map(|mode| {
            profiles::set_active(Look { profile: &V4, mode });
            read()
        });
        (dark, light)
    };
    let same = |name: &str, read: fn() -> gpui::Rgba, (dark, light): (u32, u32)| {
        assert_eq!(now(read), (rgb(dark), rgb(light)), "{name}");
    };
    same("canvas", theme::canvas, was(0x07090d, 0xe8ebf0));
    same("bg", theme::bg, was(0x0a0d12, 0xf4f5f7));
    same("surface", theme::surface, was(0x0d1117, 0xffffff));
    same("raised", theme::surface_raised, was(0x151b23, 0xf6f7f9));
    same("hover", theme::surface_hover, was(0x1c232d, 0xeceff3));
    same("border", theme::border, was(0x1f2731, 0xe1e5ea));
    same("strong", theme::border_strong, was(0x2c3643, 0xcfd6de));
    same("text", theme::text, was(0xe6ebf1, 0x18202a));
    same("muted", theme::text_muted, was(0x9aa5b4, 0x566170));
    same("subtle", theme::text_subtle, was(0x5f6b7b, 0x8b95a3));
    same("accent", theme::accent, was(0x22d3ee, 0x0891b2));
    same("hot", theme::accent_hover, was(0x67e8f9, 0x0e7490));
    same("accent soft", theme::accent_soft, was(0x0a2630, 0xdff4f9));
    same("on accent", theme::on_accent, was(0x04141a, 0xffffff));
    same("needs", theme::needs, was(0xff9f5a, 0xd9661a));
    same("needs soft", theme::needs_soft, was(0x3a2414, 0xfdeadb));
    same("running", theme::running, was(0x73b7ff, 0x2f7fd8));
    same("running soft", theme::running_soft, was(0x10233a, 0xe3eefb));
    same("purple", theme::purple, was(0xa78bfa, 0x7c5ce0));
    same("purple soft", theme::purple_soft, was(0x1e1630, 0xeee8fc));
    same("success", theme::success, was(0x4ade80, 0x1f9d55));
    same("success soft", theme::success_soft, was(0x0e2a19, 0xe1f5e9));
    same("danger", theme::danger, was(0xff7b72, 0xd73a31));
    same("danger soft", theme::danger_soft, was(0x421f24, 0xfbe5e3));
    same("warning", theme::warning, was(0xf2c66d, 0xa87800));
    same("warning soft", theme::warning_soft, was(0x40351f, 0xfbf0d4));
    same("amber", theme::amber, was(0xffb35c, 0xc9791a));
    same("gray", theme::gray, was(0x7d8794, 0x8a939f));
    same("edge", theme::edge, was(0x5a6678, 0xa3adb9));
    same("grid", theme::grid, was(0x1a212b, 0xe4e8ed));

    for (role, mark, soft) in [
        (
            AgentRole::IntakeRouter,
            was(0x6ea8fe, 0x2f7fd8),
            was(0x192d49, 0xe3eefb),
        ),
        (
            AgentRole::TaskSpecifier,
            was(0xb78cff, 0x7c5ce0),
            was(0x2d2145, 0xeee8fc),
        ),
        (
            AgentRole::ContractAgent,
            was(0xf2c66d, 0xa87800),
            was(0x40351f, 0xfbf0d4),
        ),
        (
            AgentRole::BackendAgent,
            was(0x54d6a2, 0x1f9d55),
            was(0x183c33, 0xe1f5e9),
        ),
        (
            AgentRole::TestAgent,
            was(0xf5a97f, 0xd9661a),
            was(0x40291c, 0xfdeadb),
        ),
        (
            AgentRole::Integrator,
            was(0x67d9e8, 0x0891b2),
            was(0x173740, 0xdff4f9),
        ),
        (
            AgentRole::LearningAgent,
            was(0xf08bd5, 0xb83280),
            was(0x3d2038, 0xfce7f3),
        ),
        (
            AgentRole::FeatureAgent,
            was(0x6bded8, 0x0d9488),
            was(0x163d3c, 0xccfbf1),
        ),
        (
            AgentRole::Visualizer,
            was(0xc4b5fd, 0x6d28d9),
            was(0x2a2540, 0xede9fe),
        ),
        (
            AgentRole::NotesScribe,
            was(0xe0b98a, 0x9a6b2f),
            was(0x3a2f20, 0xf6ecdc),
        ),
    ] {
        for (mode, mark, soft) in [
            (ThemeMode::Dark, mark.0, soft.0),
            (ThemeMode::Light, mark.1, soft.1),
        ] {
            profiles::set_active(Look { profile: &V4, mode });
            assert_eq!(theme::agent_color(role), rgb(mark), "{role:?}");
            assert_eq!(theme::agent_soft_color(role), rgb(soft), "{role:?}");
        }
    }
    let retired = V4.dark.agents[10];
    assert_eq!(retired, (0x8bd5ca, 0x8bd5ca, 0x1c3a36));
    assert_eq!(V4.light.agents[10], (0x0f766e, 0x0f766e, 0xe6f4f1));
    assert_eq!(agent_place(AgentRole::NotesScribe), 9);

    // The marker of the rail was mixed at each drawing; it is the same colour on a screen.
    for (mode, alphas) in [
        (ThemeMode::Dark, [0x73_u32, 0x80]),
        (ThemeMode::Light, [0x24, 0x38]),
    ] {
        profiles::set_active(Look { profile: &V4, mode });
        let mixed = theme::mix(theme::text(), theme::canvas(), 0.10);
        let marker = theme::rail_marker_bg();
        for (now, was) in [
            (marker.r, mixed.r),
            (marker.g, mixed.g),
            (marker.b, mixed.b),
        ] {
            assert_eq!(now * 255.0, (was * 255.0).round());
        }
        // And the ink of small words over a soft ground.
        let ink = theme::pill_ink(theme::running());
        let was = match mode {
            ThemeMode::Dark => theme::running(),
            ThemeMode::Light => theme::mix(theme::running(), theme::text(), 0.7),
        };
        assert_eq!(ink, was);

        let ground = if mode == ThemeMode::Dark {
            0
        } else {
            0x141e_2d00
        };
        for (shadow, alpha, y, blur) in [
            (theme::card_shadow(), alphas[0], 8.0, 28.0),
            (theme::floating_shadow(), alphas[1], 18.0, 48.0),
        ] {
            assert_eq!(shadow.len(), 1);
            assert_eq!(shadow[0].color, gpui::rgba(ground | alpha).into());
            assert_eq!(shadow[0].offset, gpui::point(px(0.0), px(y)));
            assert_eq!(shadow[0].blur_radius, px(blur));
        }
    }
    assert_eq!(theme::ui_font(), "Segoe UI Variable Text");
    assert_eq!(theme::code_font(), "Cascadia Mono");
    assert_eq!(theme::strong(), gpui::FontWeight::SEMIBOLD);
}
