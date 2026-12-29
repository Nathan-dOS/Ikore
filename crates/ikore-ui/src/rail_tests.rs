#![allow(
    clippy::unwrap_used,
    reason = "Interface tests fail at once when an element is not on screen"
)]
//! The rail in a window (`4F`): the whole button plays its icon, its neighbour does not, a pointer
//! that leaves neither cuts nor repeats the movement, and a rail that stands still asks for nothing.

use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px,
    size,
};

use crate::animated_icon::{frames_asked, take_plays};
use crate::app_model::AppModel;
use crate::motion::MotionTestGuard;

/// Every button of the rail, from top to bottom, with the icon it plays.
const RAIL: [(&str, &str); 13] = [
    ("rail-nav-home", "rail-anim-home"),
    ("new-work", "rail-action-anim:new-work"),
    ("rail-projects", "rail-action-anim:rail-projects"),
    ("rail-nav-forge", "rail-anim-forge"),
    ("rail-nav-pulsations", "rail-anim-pulsations"),
    ("rail-nav-vault", "rail-anim-vault"),
    ("rail-nav-agents", "rail-anim-agents"),
    ("rail-nav-logs", "rail-anim-logs"),
    ("rail-nav-learning", "rail-anim-learning"),
    ("rail-nav-chat", "rail-anim-chat"),
    ("rail-nav-notes", "rail-anim-notes"),
    ("rail-nav-workspace", "rail-anim-workspace"),
    ("rail-settings", "rail-action-anim:rail-settings"),
];

fn open(cx: &mut TestAppContext, height: f32) -> (Entity<AppModel>, &mut VisualTestContext) {
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.simulate_resize(size(px(1440.0), px(height)));
    settle(&model, visual);
    (model, visual)
}

fn settle(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    for _ in 0..3 {
        model.update(visual, |_, cx| cx.notify());
        visual.run_until_parked();
    }
}

fn hover(model: &Entity<AppModel>, visual: &mut VisualTestContext, place: Point<Pixels>) {
    visual.simulate_mouse_move(place, None::<MouseButton>, Modifiers::default());
    settle(model, visual);
}

/// Somewhere no icon answers.
fn away() -> Point<Pixels> {
    point(px(700.0), px(500.0))
}

#[gpui::test]
fn the_whole_button_plays_its_icon_and_the_neighbour_stays_still(cx: &mut TestAppContext) {
    let _guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(false));
    let (model, visual) = open(cx, 900.0);
    for height in [900.0, 640.0] {
        for (selector, icon) in RAIL {
            for corner in 0..4 {
                // A window of its own per corner: an icon that still plays would not start again.
                let place = {
                    visual.simulate_resize(size(px(1440.0), px(height)));
                    hover(&model, visual, away());
                    let button = visual.debug_bounds(selector).unwrap();
                    let (left, top) = (button.left() + px(1.0), button.top() + px(1.0));
                    let (right, bottom) = (button.right() - px(1.0), button.bottom() - px(1.0));
                    [
                        point(left, top),
                        point(right, top),
                        point(left, bottom),
                        point(right, bottom),
                    ][corner]
                };
                crate::animated_icon::forget_plays();
                hover(&model, visual, place);
                assert_eq!(
                    take_plays(),
                    [icon],
                    "corner {corner} of {selector} at {height}"
                );
            }
        }
    }
}

#[gpui::test]
fn the_keyboard_and_a_press_play_the_icon_too(cx: &mut TestAppContext) {
    let _guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(false));
    cx.update(crate::shell::register_navigation_keybindings);
    let (model, visual) = open(cx, 900.0);
    hover(&model, visual, away());
    crate::animated_icon::forget_plays();

    let mut reached = Vec::new();
    for _ in 0..60 {
        visual.update(|window, _| window.focus_next());
        settle(&model, visual);
        reached.extend(take_plays());
    }
    for (selector, icon) in RAIL {
        assert!(
            reached.iter().any(|play| play == icon),
            "the focus of the keyboard did not play {selector}: {reached:?}"
        );
    }

    // A press on an icon that already finished plays it again, with the pointer still on it.
    let place = visual.debug_bounds("rail-nav-forge").unwrap().center();
    hover(&model, visual, place);
    crate::animated_icon::forget_plays();
    visual.simulate_mouse_down(place, MouseButton::Left, Modifiers::default());
    settle(&model, visual);
    assert_eq!(take_plays(), ["rail-anim-forge"]);
}

#[gpui::test]
fn reduced_motion_and_a_rail_at_rest_ask_for_no_frame(cx: &mut TestAppContext) {
    let _guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(true));
    let (model, visual) = open(cx, 900.0);
    let before = frames_asked();
    for (selector, _) in RAIL {
        let place = visual.debug_bounds(selector).unwrap().center();
        hover(&model, visual, place);
        visual.simulate_mouse_down(place, MouseButton::Left, Modifiers::default());
        settle(&model, visual);
    }
    assert_eq!(frames_asked(), before, "reduced motion still moved");
    assert!(take_plays().is_empty());

    crate::motion::set_qa_motion_override(Some(false));
    visual.simulate_mouse_up(away(), MouseButton::Left, Modifiers::default());
    hover(&model, visual, away());
    crate::animated_icon::forget_plays();
    let before = frames_asked();
    settle(&model, visual);
    assert!(take_plays().is_empty());
    assert_eq!(frames_asked(), before, "a rail at rest asked for frames");
}

#[gpui::test]
fn rail_live_icons_keep_triggers_reduced_motion_and_contrast_across_profiles(
    cx: &mut TestAppContext,
) {
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::appearance::surface_tests::contrast;
    use crate::theme::{self, ThemeMode, ThemeTestGuard};

    let _theme = ThemeTestGuard::new();
    let _motion = MotionTestGuard::new();

    // Rail text, icons and attention marks keep contrast over canvas and active marker in all looks.
    for profile in &PROFILES {
        let (letter, mark) = if profile.id() == "high-contrast" {
            (7.0, 4.5)
        } else {
            (4.5, 3.0)
        };
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let look = Look { profile, mode };
            profiles::set_active(look);
            // Inactive buttons paint text_muted() over canvas(); active/hovered buttons paint
            // text() over rail_marker_bg(); focus rings and attention dots sit over both grounds.
            for ink in [theme::text(), theme::text_muted()] {
                let ratio = contrast(ink, theme::canvas());
                assert!(
                    ratio >= letter,
                    "{}: rail ink {ink:?} on canvas gave {ratio:.2} < {letter}",
                    look.label()
                );
            }
            let active_ratio = contrast(theme::text(), theme::rail_marker_bg());
            assert!(
                active_ratio >= letter,
                "{}: active rail text on marker gave {active_ratio:.2} < {letter}",
                look.label()
            );
            for ground in [theme::canvas(), theme::rail_marker_bg()] {
                for dot in [
                    theme::words(theme::needs()),
                    theme::danger(),
                    theme::accent(),
                ] {
                    let ratio = contrast(dot, ground);
                    assert!(
                        ratio >= mark,
                        "{}: rail mark {dot:?} on {ground:?} gave {ratio:.2} < {mark}",
                        look.label()
                    );
                }
            }
        }
    }

    // Live triggers, zero focus shift and reduced motion hold under 2 px profiles.
    for look in [
        Look {
            profile: &PROFILES[1],
            mode: ThemeMode::Light,
        },
        Look {
            profile: &PROFILES[5],
            mode: ThemeMode::Dark,
        },
    ] {
        profiles::set_active(look);
        crate::motion::set_qa_motion_override(Some(false));
        let mut cx = cx.clone();
        cx.update(crate::shell::register_navigation_keybindings);
        let (model, visual) = open(&mut cx, 900.0);
        hover(&model, visual, away());

        let rest_bounds: Vec<(&str, gpui::Bounds<Pixels>)> = RAIL
            .iter()
            .map(|(sel, _)| (*sel, visual.debug_bounds(sel).expect(sel)))
            .collect();

        for (selector, icon) in [
            ("rail-nav-forge", "rail-anim-forge"),
            ("rail-nav-workspace", "rail-anim-workspace"),
            ("rail-settings", "rail-action-anim:rail-settings"),
        ] {
            let place = visual.debug_bounds(selector).expect(selector).center();
            crate::animated_icon::forget_plays();
            hover(&model, visual, place);
            assert_eq!(
                take_plays(),
                [icon],
                "{}: hovering {selector} did not play {icon}",
                look.label()
            );
            hover(&model, visual, away());
        }

        // Tabbing through the rail must not shift any button's width or height.
        for _ in 0..30 {
            visual.update(|window, _| window.focus_next());
            settle(&model, visual);
            for (sel, expected) in &rest_bounds {
                let now = visual.debug_bounds(sel).expect(sel);
                assert_eq!(
                    now.size,
                    expected.size,
                    "{}: focus shifted size of {sel}",
                    look.label()
                );
            }
        }

        // Reduced motion stays completely still.
        crate::motion::set_qa_motion_override(Some(true));
        crate::animated_icon::forget_plays();
        let before = frames_asked();
        for (selector, _) in [
            ("rail-nav-forge", "rail-anim-forge"),
            ("rail-nav-workspace", "rail-anim-workspace"),
        ] {
            let place = visual.debug_bounds(selector).expect(selector).center();
            hover(&model, visual, place);
            visual.simulate_mouse_down(place, MouseButton::Left, Modifiers::default());
            settle(&model, visual);
        }
        assert_eq!(
            frames_asked(),
            before,
            "{}: reduced motion asked for frames",
            look.label()
        );
        assert!(take_plays().is_empty(), "{}", look.label());
    }
}

/// A tooltip starting at the cursor used to cover part of the label ("For...Forge").
#[gpui::test]
fn appearance_rail_tips_clear_the_labels_without_moving_the_buttons(cx: &mut TestAppContext) {
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::theme::{ThemeMode, ThemeTestGuard};

    let _theme = ThemeTestGuard::new();
    let _motion = MotionTestGuard::new();
    for (index, mode, height, reduced) in [
        (1, ThemeMode::Light, 800.0, false),
        (5, ThemeMode::Dark, 640.0, true),
    ] {
        let mut cx = cx.clone();
        profiles::set_active(Look {
            profile: &PROFILES[index],
            mode,
        });
        crate::motion::set_qa_motion_override(Some(reduced));
        let (model, visual) = open(&mut cx, height);
        visual.simulate_resize(size(px(960.0), px(height)));
        for selector in ["rail-nav-forge", "rail-nav-vault", "rail-settings"] {
            for offset in [0.0, -30.0, 30.0] {
                hover(&model, visual, away());
                let rail = visual.debug_bounds("rail").unwrap();
                let button = visual.debug_bounds(selector).unwrap();
                hover(&model, visual, button.center() + point(px(offset), px(0.0)));
                visual
                    .executor()
                    .advance_clock(std::time::Duration::from_millis(600));
                visual.run_until_parked();
                let tip = visual
                    .debug_bounds("tooltip")
                    .expect("the rail still names each target");
                assert!(
                    tip.left() > rail.right() && tip.left() <= rail.right() + px(12.0),
                    "{selector} at {offset} must clear the rail at {:?}, got {tip:?}",
                    rail.right()
                );
                assert!(tip.right() <= px(960.0) && tip.bottom() <= px(height));
                assert_eq!(visual.debug_bounds(selector).unwrap(), button);
            }
        }
    }
}
