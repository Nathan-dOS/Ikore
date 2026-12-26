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
