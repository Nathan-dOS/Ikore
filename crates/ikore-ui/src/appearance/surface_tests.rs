//! The actual shell controls, rather than the catalogue in isolation (4G, T09 and T11).
use gpui::{Refineable, Style, Styled, div, prelude::*, px};

use super::profiles::{self, Look, PROFILES};
use crate::theme::{ThemeMode, ThemeTestGuard};
use crate::widgets::{self, ButtonVariant};

fn style(mut view: impl Styled) -> Style {
    let mut style = Style::default();
    style.refine(view.style());
    style
}

#[test]
fn the_shell_uses_the_control_and_sheet_corners_of_each_look() {
    let _guard = ThemeTestGuard::new();
    for (profile, (button, sheet)) in PROFILES.iter().zip([
        (6., 14.),
        (2., 8.),
        (9., 18.),
        (3., 9.),
        (12., 20.),
        (4., 10.),
    ]) {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            profiles::set_active(Look { profile, mode });
            let frame = widgets::settings_size(widgets::button_frame(
                div().id("try"),
                ButtonVariant::Secondary,
                true,
            ));
            assert_eq!(
                style(frame).corner_radii.top_left,
                px(button).into(),
                "{}",
                profile.id()
            );
            let panel = style(crate::sheet::look(div().absolute()));
            assert_eq!(panel.corner_radii.top_left, px(sheet).into());
            assert_eq!(panel.position, gpui::Position::Absolute);
            assert_eq!(panel.border_widths.left, px(1.).into());
        }
    }
}

// Same sRGB calculation as the design check, applied to the ink supplied to
// widgets after role resolution. No rounding at the acceptance boundary.
fn contrast(a: gpui::Rgba, b: gpui::Rgba) -> f64 {
    let light = |c: gpui::Rgba| {
        let [r, g, b] = [c.r, c.g, c.b].map(|v| {
            let v = f64::from(v);
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

#[test]
fn small_words_and_marks_keep_their_contrast_after_selection_and_hover() {
    use crate::theme;
    use gpui::rgb;
    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        let (letter, mark) = if profile.id() == "high-contrast" {
            (7.0, 4.5)
        } else {
            (4.5, 3.0)
        };
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let look = Look { profile, mode };
            profiles::set_active(look);
            let p = look.palette();
            let lit = theme::mix(theme::text(), theme::surface_raised(), 0.035);
            let lit = gpui::Rgba {
                r: (lit.r * 255.).round() / 255.,
                g: (lit.g * 255.).round() / 255.,
                b: (lit.b * 255.).round() / 255.,
                a: 1.,
            };
            assert_eq!(lit, rgb(p.lit));
            let grounds = [
                theme::canvas(),
                theme::bg(),
                theme::surface(),
                theme::surface_raised(),
                theme::surface_hover(),
                theme::accent_soft(),
                lit,
            ];
            for (ink, soft, word) in [
                (theme::needs(), theme::needs_soft(), p.needs.word),
                (theme::purple(), theme::purple_soft(), p.purple.word),
                (theme::amber(), theme::warning_soft(), p.amber.word),
                (theme::warning(), theme::warning_soft(), p.warning.word),
            ] {
                let text = theme::words(ink);
                assert_eq!(text, rgb(word));
                for ground in grounds {
                    assert!(
                        contrast(ink, ground) >= mark,
                        "{} {ink:?} on {ground:?}",
                        look.label()
                    );
                    assert!(
                        contrast(text, ground) >= letter,
                        "{} {text:?} on {ground:?}",
                        look.label()
                    );
                }
                assert!(
                    contrast(text, soft) >= letter,
                    "{} {text:?} on {soft:?}",
                    look.label()
                );
                assert_eq!(theme::pill_ink(ink), text);
            }
            for ground in grounds {
                for color in [
                    theme::text(),
                    theme::text_muted(),
                    theme::text_subtle(),
                    theme::accent(),
                    theme::success(),
                    theme::running(),
                    theme::danger(),
                    theme::words(theme::gray()),
                ] {
                    assert!(
                        contrast(color, ground) >= letter,
                        "{} {color:?} on {ground:?}",
                        look.label()
                    );
                }
            }
            for action in [theme::accent(), theme::accent_hover()] {
                assert!(contrast(theme::on_accent(), action) >= letter);
            }
            for ground in [theme::canvas(), theme::surface(), theme::surface_raised()] {
                assert!(contrast(theme::border_strong(), ground) >= 3.0);
            }
        }
    }
}

#[test]
fn appearance_decisions_keep_quiet_words_readable_as_the_new_item_fades() {
    use crate::{needs_you::card::fresh_ground, theme};
    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        let limit = if profile.id() == "high-contrast" {
            7.
        } else {
            4.5
        };
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let look = Look { profile, mode };
            profiles::set_active(look);
            for ground in [theme::surface(), theme::surface_raised()] {
                assert_eq!(fresh_ground(ground, 1.), ground);
                assert_ne!(fresh_ground(ground, 0.), ground);
                for i in 0..=32 {
                    let bg = fresh_ground(ground, i as f32 / 32.);
                    for ink in [
                        theme::text_subtle(),
                        theme::text_muted(),
                        theme::words(theme::needs()),
                        theme::accent(),
                        theme::running(),
                        theme::danger(),
                        theme::success(),
                    ] {
                        let ratio = contrast(ink, bg);
                        assert!(
                            ratio >= limit,
                            "{} at {i}, {ink:?} on {bg:?} gives {ratio}",
                            look.label()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn appearance_review_checks_agents_lines_and_the_graph_on_their_actual_surfaces() {
    use crate::theme;
    use gpui::rgb;
    use ikore_core::llm::AgentRole;
    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        let (letter, mark) = if profile.id() == "high-contrast" {
            (7., 4.5)
        } else {
            (4.5, 3.)
        };
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let look = Look { profile, mode };
            profiles::set_active(look);
            let p = look.palette();
            assert!(contrast(theme::edge(), theme::canvas()) >= mark);
            for role in AgentRole::ALL {
                let ink = theme::agent_words(role);
                assert!(contrast(ink, theme::agent_soft_color(role)) >= letter);
                for bg in [
                    theme::canvas(),
                    theme::surface(),
                    theme::surface_raised(),
                    theme::bg(),
                    theme::accent_soft(),
                    theme::surface_hover(),
                ] {
                    assert!(contrast(ink, bg) >= letter, "{} {role:?}", look.label());
                    assert!(
                        contrast(theme::agent_color(role), bg) >= mark,
                        "{} {role:?}",
                        look.label()
                    );
                }
            }
            for (bg, sign) in [
                (rgb(p.added), theme::success()),
                (rgb(p.removed), theme::danger()),
            ] {
                for color in [theme::text(), theme::text_subtle(), sign] {
                    assert!(
                        contrast(color, bg) >= letter,
                        "{} {color:?} on {bg:?}",
                        look.label()
                    );
                }
            }
            // Only added and context lines offer a note.
            assert!(contrast(theme::accent(), rgb(p.added)) >= letter);
        }
    }
}
