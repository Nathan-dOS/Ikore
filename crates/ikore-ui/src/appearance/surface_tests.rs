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
pub(crate) fn contrast(a: gpui::Rgba, b: gpui::Rgba) -> f64 {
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

#[test]
fn appearance_selected_controls_keep_distinct_focus_ring_in_two_pixel_profiles() {
    use crate::appearance::geometry::focus_ring_color;
    use crate::theme;
    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        let two_px = profile.shape.outline >= 2.0;
        let mark = if profile.id() == "high-contrast" {
            4.5
        } else {
            3.0
        };
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let look = Look { profile, mode };
            profiles::set_active(look);
            let ring = focus_ring_color(Some(theme::accent().into()), theme::accent());
            if two_px {
                assert_ne!(
                    ring,
                    theme::accent(),
                    "{}: selected accent border needs a distinct focus ring at 2 px",
                    look.label()
                );
                for ground in [theme::surface(), theme::accent_soft(), theme::canvas()] {
                    assert!(
                        contrast(ring, ground) >= mark,
                        "{}: focus ring contrast too low on {ground:?}",
                        look.label()
                    );
                }
            } else {
                assert_eq!(ring, theme::accent());
            }
            // Non-accent borders keep the accent focus ring even at 2 px.
            assert_eq!(
                focus_ring_color(Some(theme::border_strong().into()), theme::accent()),
                theme::accent()
            );
        }
    }
}

#[gpui::test]
fn appearance_reveal_action_preserves_disabled_opacity_at_forge_limit(
    cx: &mut gpui::TestAppContext,
) {
    use crate::appearance::geometry::revealed_opacity;
    let _guard = ThemeTestGuard::new();
    profiles::set_active(Look {
        profile: &PROFILES[0],
        mode: ThemeMode::Light,
    });
    let model = cx.new(crate::app_model::AppModel::new_for_test);
    model.update(cx, |_, cx| {
        let mut disabled = crate::widgets::small_icon_control(
            "forge-limit-more",
            crate::icons::Icon::Plus,
            "Hold one feature more",
            false,
            cx,
            |_, _, _| {},
        );
        let mut enabled = crate::widgets::small_icon_control(
            "forge-limit-less",
            crate::icons::Icon::Minus,
            "Hold one feature less",
            true,
            cx,
            |_, _, _| {},
        );
        assert_eq!(revealed_opacity(disabled.style()), 0.45);
        assert_eq!(revealed_opacity(enabled.style()), 1.0);
    });
}

#[test]
fn appearance_stepper_and_declined_surfaces_keep_readable_contrast() {
    use crate::theme;
    use gpui::BorderStyle;
    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        let limit = if profile.id() == "high-contrast" {
            7.0
        } else {
            4.5
        };
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let look = Look { profile, mode };
            profiles::set_active(look);

            for current_fill in [
                theme::danger(),
                theme::warning(),
                theme::success(),
                theme::running(),
            ] {
                let (fill, ink) = widgets::stepper_current_colors(current_fill);
                let ratio = contrast(theme::words(ink), fill);
                assert!(
                    ratio >= limit,
                    "{}: stepper current badge {ink:?} on {fill:?} gave {ratio:.2} < {limit}",
                    look.label()
                );
            }

            let declined = style(crate::forge_v4::view::declined_surface());
            assert_eq!(declined.opacity.unwrap_or(1.0), 1.0, "{}", look.label());
            assert_eq!(
                declined.background,
                Some(gpui::Fill::Color(theme::bg().into())),
                "{}",
                look.label()
            );
            assert_eq!(
                declined.border_style,
                BorderStyle::Dashed,
                "{}",
                look.label()
            );
        }
    }
    // v4 preserves legacy stepper warning fill and dimmed declined surface.
    profiles::set_active(Look {
        profile: &profiles::V4,
        mode: ThemeMode::Light,
    });
    assert_eq!(
        widgets::stepper_current_colors(theme::warning()),
        (theme::warning(), theme::on_accent())
    );
    let v4_declined = style(crate::forge_v4::view::declined_surface());
    assert_eq!(v4_declined.opacity, Some(0.62));
}

#[test]
fn appearance_technical_controls_keep_their_boxes_and_log_text_uses_word_ink() {
    use crate::logs_v4::{data::Tone, run};
    use crate::workspace_v4::view_bars;
    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let look = Look { profile, mode };
            profiles::set_active(look);
            let p = look.palette();
            let button = style(view_bars::action("test", None, "Edit", false));
            assert_eq!(
                button.corner_radii.top_left,
                px(profile.shape.control_radius).into(),
                "{}",
                profile.id()
            );
            assert_eq!(button.size.height, px(24.).into());
            let track = style(view_bars::choices("test-group"));
            assert_eq!(track.border_widths.left, px(1.).into());
            let min = if profile.id() == "high-contrast" {
                7.
            } else {
                4.5
            };
            assert_eq!(run::line_ink(Tone::Warn), gpui::rgb(p.warning.word));
            for tone in [
                Tone::Bad,
                Tone::Warn,
                Tone::Good,
                Tone::Muted,
                Tone::Prompt,
                Tone::Plain,
            ] {
                for ground in [p.surface, p.raised, p.bg] {
                    assert!(
                        contrast(run::line_ink(tone), gpui::rgb(ground)) >= min,
                        "{} {mode:?} {tone:?}",
                        profile.id()
                    );
                }
            }
        }
    }
}

#[test]
fn appearance_lote3_review_pill_ink_and_selected_link_contrast() {
    use crate::theme;
    use crate::workspace_v4::pick;
    use gpui::{HighlightStyle, Rgba};
    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        let floor = if profile.id() == "high-contrast" {
            7.0
        } else {
            4.5
        };
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let look = Look { profile, mode };
            profiles::set_active(look);

            // Finding 8: `pill_ink` and `pill_ground` must keep >= 4.5 / >= 7.0 across all tones,
            // including `gray` and High Contrast `needs`.
            for tone in [
                theme::gray(),
                theme::needs(),
                theme::amber(),
                theme::warning(),
                theme::success(),
                theme::running(),
                theme::purple(),
                theme::danger(),
            ] {
                let ink = theme::pill_ink(tone);
                let ground = theme::pill_ground(tone, theme::mix(tone, theme::surface(), 0.16));
                let ratio = contrast(ink, ground);
                assert!(
                    ratio >= floor,
                    "{}: pill {ink:?} on {ground:?} gave {ratio:.4} < {floor}",
                    look.label()
                );
            }

            // Finding 14: selected Markdown link over `code_selection` must keep >= 4.5 / >= 7.0.
            let sel = theme::code_selection(theme::mix(theme::accent(), theme::surface(), 0.34));
            let dressed = pick::dressed(
                vec![(
                    0..4,
                    HighlightStyle {
                        color: Some(theme::accent().into()),
                        ..Default::default()
                    },
                )],
                &[(0..4, sel)],
            );
            let link_ink: Rgba = dressed[0].1.color.expect("selected link keeps ink").into();
            let link_bg: Rgba = dressed[0]
                .1
                .background_color
                .expect("selected link keeps selection bg")
                .into();
            let link_ratio = contrast(link_ink, link_bg);
            assert!(
                link_ratio >= floor,
                "{}: selected Markdown link gave {link_ratio:.4} < {floor}",
                look.label()
            );
        }
    }
}

#[test]
fn appearance_lote3_review_technical_contrast_and_controls() {
    use crate::agent_console::projection::OutputStream;
    use crate::agent_console::view as console_view;
    use crate::logs_v4::{explore, run};
    use crate::review_view;
    use crate::theme;
    use crate::workspace_v4::{search, view as ws_view, view_bars};
    use gpui::BorderStyle;

    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        let floor = if profile.id() == "high-contrast" {
            7.0
        } else {
            4.5
        };
        let outline = profile.shape.outline;
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let look = Look { profile, mode };
            profiles::set_active(look);

            // Finding 1: agent console stdout warning lines must use word ink.
            for line in ["warning: unused import", "! retry pending"] {
                let ink = console_view::output_line_ink(OutputStream::Stdout, line);
                for ground in [theme::canvas(), theme::surface(), theme::surface_hover()] {
                    let ratio = contrast(ink, ground);
                    assert!(
                        ratio >= floor,
                        "{}: stdout warning {line:?} gave {ratio:.4} < {floor}",
                        look.label()
                    );
                }
            }

            // Finding 2: workspace notice strips (stale/aside/truncated/branch) must pass contrast.
            for tone in [
                theme::amber(),
                theme::needs(),
                theme::warning(),
                theme::purple(),
                theme::success(),
                theme::danger(),
            ] {
                let bg = view_bars::notice_ground(tone);
                for ink in [
                    view_bars::notice_strong_ink(tone),
                    theme::text(),
                    theme::text_muted(),
                    theme::text_subtle(),
                ] {
                    let ratio = contrast(ink, bg);
                    assert!(
                        ratio >= floor,
                        "{}: notice strip {ink:?} on {bg:?} gave {ratio:.4} < {floor}",
                        look.label()
                    );
                }
            }

            // Finding 3: modified file name and `"M"` badge keep contrast on surface/hover/selection.
            let mod_name = ws_view::tree_file_name_ink(Some(theme::warning()), false);
            let mod_badge = ws_view::tree_change_ink(Some(theme::warning()));
            for ground in [
                theme::surface(),
                theme::surface_hover(),
                theme::accent_soft(),
            ] {
                assert!(
                    contrast(mod_name, ground) >= floor,
                    "{}: modified file name contrast too low",
                    look.label()
                );
                assert!(
                    contrast(mod_badge, ground) >= floor,
                    "{}: M badge contrast too low",
                    look.label()
                );
            }

            // Finding 11: selected search hit row ground keeps subtle detail and accent match readable.
            let hit_bg = search::selected_hit_ground();
            for ink in [theme::text(), theme::text_subtle(), theme::accent()] {
                let ratio = contrast(ink, hit_bg);
                assert!(
                    ratio >= floor,
                    "{}: search hit {ink:?} on {hit_bg:?} gave {ratio:.4} < {floor}",
                    look.label()
                );
            }

            // Findings 6 & 12: Logs play/body buttons and Review HITL buttons follow profile outline.
            let play = style(run::play_button_frame(false));
            assert_eq!(
                play.border_widths.left,
                px(outline).into(),
                "{}",
                look.label()
            );
            let body_btn = style(run::body_button_frame("test-body-btn".into()));
            assert_eq!(
                body_btn.border_widths.left,
                px(outline).into(),
                "{}",
                look.label()
            );
            for variant in [
                ButtonVariant::Primary,
                ButtonVariant::Secondary,
                ButtonVariant::Danger,
            ] {
                let hitl = style(review_view::hitl_button_frame("test-hitl", variant, true));
                assert_eq!(
                    hitl.border_widths.left,
                    px(outline).into(),
                    "{}",
                    look.label()
                );
                assert_eq!(
                    hitl.corner_radii.top_left,
                    px(profile.shape.control_radius).into(),
                    "{}",
                    look.label()
                );
            }

            // Finding 7a: variable slot chip preserves dashed border style before control_edge.
            let chip = style(explore::slot_chip(true));
            assert_eq!(chip.border_style, BorderStyle::Dashed, "{}", look.label());
        }
    }
}

#[test]
fn appearance_lote4a_exceptions_keep_contrast_corners_and_full_opacity() {
    use crate::context_rail;
    use crate::observatory_v4;
    use crate::pulsations_v4::{self, history::State};
    use crate::shell;
    use crate::theme::{self, night};

    let _guard = ThemeTestGuard::new();
    let plate = gpui::rgb(0x090d15);
    for profile in &PROFILES {
        let floor = if profile.id() == "high-contrast" {
            7.0
        } else {
            4.5
        };
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let look = Look { profile, mode };
            profiles::set_active(look);

            // Observatory: accent over the always-night Sky stays readable in Dark and Light.
            let sky_accent = observatory_v4::view::night_accent();
            let sky_ratio = contrast(sky_accent, plate);
            assert!(
                sky_ratio >= floor,
                "{}: observatory night_accent gave {sky_ratio:.2} < {floor}",
                look.label()
            );

            // Observatory: amber chip uses opaque pill ground and word ink.
            let amber_chip = style(observatory_v4::panel::amber_chip_div("2 to repair".into()));
            assert_eq!(
                amber_chip.text.color,
                Some(theme::words(theme::amber()).into()),
                "{}",
                look.label()
            );
            assert_eq!(
                amber_chip.background,
                Some(gpui::Fill::Color(theme::warning_soft().into())),
                "{}",
                look.label()
            );
            assert!(
                contrast(theme::words(theme::amber()), theme::warning_soft()) >= floor,
                "{}: amber chip contrast too low",
                look.label()
            );

            // Pulsations: state chips use word ink across every state, segments use control_radius,
            // and dimmed/future rows keep full opacity (1.0) in profiles.
            for (state, ground, ink) in [
                (State::NeedsYou, theme::needs_soft(), theme::needs()),
                (State::WaitingQuota, theme::warning_soft(), theme::warning()),
                (State::Running, theme::running_soft(), theme::running()),
                (State::Asking, theme::purple_soft(), theme::purple()),
                (State::Failed, theme::danger_soft(), theme::danger()),
                (State::Done, theme::success_soft(), theme::success()),
                (State::Queued, theme::surface_raised(), theme::text_muted()),
            ] {
                let chip = style(pulsations_v4::view::state_chip_div(state));
                let word = theme::words(ink);
                assert_eq!(
                    chip.text.color,
                    Some(word.into()),
                    "{}: state_chip {state:?} must use word ink",
                    look.label()
                );
                assert!(
                    contrast(word, ground) >= floor,
                    "{}: state_chip {state:?} contrast too low",
                    look.label()
                );
            }
            let seg = style(pulsations_v4::view::segment_frame("pulse-view-map", true));
            assert_eq!(
                seg.corner_radii.top_left,
                px(profile.shape.control_radius).into(),
                "{}",
                look.label()
            );
            assert_eq!(
                pulsations_v4::panel::hidden_pipeline_opacity(),
                1.0,
                "{}",
                look.label()
            );
            assert_eq!(
                pulsations_v4::sheet::future_moment_opacity(),
                1.0,
                "{}",
                look.label()
            );

            // Rail and context_rail: marker and next-step rows follow profile control_radius.
            let marker = style(shell::rail_marker_frame(0.0, px(48.0), px(20.0)));
            assert_eq!(
                marker.corner_radii.top_left,
                px(profile.shape.control_radius).into(),
                "{}",
                look.label()
            );
            let step = style(context_rail::step_row_frame(
                "rail-step-try".into(),
                "rail-step-try".into(),
                true,
            ));
            assert_eq!(
                step.corner_radii.top_left,
                px(profile.shape.control_radius).into(),
                "{}",
                look.label()
            );
            assert_eq!(night::ground(), gpui::rgb(0x03050b));
        }
    }

    // v4 preserves legacy dimmed opacities and RADIUS_MD rail marker.
    profiles::set_active(Look {
        profile: &profiles::V4,
        mode: ThemeMode::Dark,
    });
    assert_eq!(pulsations_v4::panel::hidden_pipeline_opacity(), 0.55);
    assert_eq!(pulsations_v4::sheet::future_moment_opacity(), 0.36);
    let v4_marker = style(shell::rail_marker_frame(0.0, px(48.0), px(20.0)));
    assert_eq!(v4_marker.corner_radii.top_left, px(theme::RADIUS_MD).into());
}

/// Lote 4B final live inventory: untouched live screens and overlays (`learning_view`,
/// `scope_request_view`, `agents_view::fallback_panel`) must paint 2 px profile outlines in
/// High Contrast rather than fixed 1 px v4 borders.
#[gpui::test]
fn appearance_lote4b_live_inventory_surfaces_paint_profile_frames(cx: &mut gpui::TestAppContext) {
    use gpui::{Context, Render, Window, size};
    use ikore_core::llm::AgentRole;
    use ikore_core::orchestration::composition::Risk;
    use ikore_core::persistence_service::{
        CliFallbackCheckpoint, PulsationStage, ScopeRequestView,
    };

    let _guard = ThemeTestGuard::new();
    let hc = Look {
        profile: &PROFILES[5],
        mode: ThemeMode::Light,
    };
    profiles::set_active(hc);

    // 1. Learning view card must paint a 2 px profile frame in High Contrast.
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.simulate_resize(size(px(1280.0), px(800.0)));
    model.update(visual, |m, cx| m.select_view(crate::AppView::Learning, cx));
    visual.run_until_parked();
    assert!(visual.debug_bounds("learning-panel").is_some());
    // Render learning_panel standalone so shell-frame's outline cannot mask a missing card frame.
    struct StandaloneLearning(gpui::Entity<crate::app_model::AppModel>);
    impl Render for StandaloneLearning {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let panel = self
                .0
                .update(cx, |m, cx| crate::learning_view::learning_panel(m, cx));
            div().size_full().child(panel)
        }
    }
    let (_, learn_cx) = visual.add_window_view(|_, _| StandaloneLearning(model.clone()));
    learn_cx.simulate_resize(size(px(960.0), px(640.0)));
    learn_cx.run_until_parked();
    assert!(
        learn_cx.debug_bounds("outline").is_some(),
        "learning_view card must call .frame() for 2 px profiles"
    );
    learn_cx.update(|window, _| window.remove_window());

    // 2. Scope request card must paint a 2 px profile frame in High Contrast.
    struct StandaloneScope(ScopeRequestView);
    impl Render for StandaloneScope {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(crate::scope_request_view::scope_request_card(&self.0))
        }
    }
    let scope = ScopeRequestView {
        request_id: "req-1".into(),
        checkpoint_id: "chk-1".into(),
        stage: PulsationStage::Code,
        unit_key: "code-1".into(),
        state: "pending".into(),
        accepted: Vec::new(),
        refused: Vec::new(),
        agent_message: None,
        derivation_sha256: "0".repeat(64),
        risk_before: Risk::Low,
        risk_after: Risk::High,
        remaining_extra_invocations: 1,
    };
    let (_, scope_cx) = visual.add_window_view(|_, _| StandaloneScope(scope));
    scope_cx.simulate_resize(size(px(640.0), px(400.0)));
    scope_cx.run_until_parked();
    assert!(
        scope_cx.debug_bounds("outline").is_some(),
        "scope_request_view card must call .frame() for 2 px profiles"
    );
    scope_cx.update(|window, _| window.remove_window());

    // 3. Fallback panel card (shown in Companion dock) must paint a 2 px profile frame.
    struct StandaloneFallback {
        model: gpui::Entity<crate::app_model::AppModel>,
        fallback: CliFallbackCheckpoint,
    }
    impl Render for StandaloneFallback {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let panel = self.model.update(cx, |_, cx| {
                crate::agents_view::fallback_panel(&self.fallback, false, false, cx)
            });
            div().size_full().child(panel)
        }
    }
    let fallback = CliFallbackCheckpoint {
        checkpoint_id: "chk-1".into(),
        pulsation_id: "pulse-1".into(),
        project_id: "proj-1".into(),
        feature_name: "Feature".into(),
        stage: PulsationStage::Code,
        agent_role: AgentRole::BackendAgent,
        terminal_run_id: None,
        error_code: "cli_timeout".into(),
        diagnostic: "Timed out".into(),
        state_version: 1,
        created_at: "2026-12-28T00:00:00Z".into(),
    };
    let (_, fb_cx) = visual.add_window_view(|_, _| StandaloneFallback {
        model: model.clone(),
        fallback,
    });
    fb_cx.simulate_resize(size(px(800.0), px(400.0)));
    fb_cx.run_until_parked();
    assert!(
        fb_cx.debug_bounds("outline").is_some(),
        "agents_view::fallback_panel must call .frame() for 2 px profiles"
    );
    fb_cx.update(|window, _| window.remove_window());
}

/// Clean-context Lot 4 review regressions: verifies History moment avatars, Map/Trace idle
/// run-order discs, Observatory busy onboarding & floating pill borders, Forge host adjustment
/// heading ink, Review failure choices frame contrast, and topline disabled opacity across all
/// 12 profile/mode combinations.
#[test]
fn appearance_lote4_clean_review_contrast_and_opacity() {
    let _guard = ThemeTestGuard::new();
    let roles = [
        "intake",
        "specifier",
        "contract",
        "backend",
        "test",
        "integrator",
        "feature",
        "learning",
        "visualizer",
        "triage",
        "dependencies",
    ];
    for profile in &PROFILES {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let look = Look { profile, mode };
            profiles::set_active(look);
            let min_text = if profile.id() == "high-contrast" {
                7.0
            } else {
                4.5
            };

            // Finding #2: History tab agent, user, system, and future avatars.
            for (yours, agent, future) in [
                (true, None, false),
                (false, None, false),
                (false, None, true),
                (false, Some("backend"), true),
            ]
            .into_iter()
            .chain(roles.iter().map(|role| (false, Some(*role), false)))
            {
                let (bg, ink) =
                    crate::pulsations_v4::sheet::moment_avatar_colors(yours, agent, future);
                let ratio = contrast(ink, bg);
                assert!(
                    ratio >= min_text,
                    "{} {:?} moment avatar (yours={yours}, agent={agent:?}, future={future}): {ratio:.2} < {min_text}",
                    profile.id(),
                    mode
                );
            }

            // Finding #3: Map & Trace run-order discs (idle and reached) over surface().
            for reached in [false, true] {
                let (fill, ink) = crate::pulsations_v4::map::order_disc_colors(reached);
                let painted = crate::theme::mix(fill, crate::theme::surface(), fill.a);
                let ratio = contrast(ink, painted);
                assert!(
                    ratio >= min_text,
                    "{} {:?} order disc (reached={reached}): {ratio:.2} < {min_text}",
                    profile.id(),
                    mode
                );
            }

            // Finding #4: Observatory onboarding busy rows stay full opacity in profiles.
            assert_eq!(
                crate::observatory_v4::charge::onboarding_row_opacity(true),
                1.0,
                "{} {:?} onboarding busy row must stay full opacity",
                profile.id(),
                mode
            );

            // Finding #6: Forge turn_notices heading ink over surface().
            let forge_ratio = contrast(
                crate::forge_view::turn_notice_heading_ink(),
                crate::theme::surface(),
            );
            assert!(
                forge_ratio >= min_text,
                "{} {:?} forge turn_notices heading: {forge_ratio:.2} < {min_text}",
                profile.id(),
                mode
            );

            // Finding #7: Review failure_choices_card border visible over surface() (>= 3:1).
            let border_ratio = contrast(
                crate::review_brief_view::failure_choices_border_color(),
                crate::theme::surface(),
            );
            assert!(
                border_ratio >= 3.0,
                "{} {:?} failure_choices_card border: {border_ratio:.2} < 3.0",
                profile.id(),
                mode
            );

            // Finding #9 (shell.rs): disabled topline-show-panel keeps full opacity in profiles.
            assert_eq!(
                crate::shell::topline_show_panel_opacity(true, 1.0),
                1.0,
                "{} {:?} topline-show-panel must stay full opacity",
                profile.id(),
                mode
            );
        }
    }

    // Legacy v4 preserves original opacities and border tokens unchanged.
    profiles::set_active(Look {
        profile: &profiles::V4,
        mode: ThemeMode::Dark,
    });
    assert_eq!(
        crate::observatory_v4::charge::onboarding_row_opacity(true),
        0.5
    );
    assert_eq!(crate::shell::topline_show_panel_opacity(true, 1.0), 0.55);
    assert_eq!(
        crate::review_brief_view::failure_choices_border_color(),
        crate::theme::warning_soft()
    );
}
