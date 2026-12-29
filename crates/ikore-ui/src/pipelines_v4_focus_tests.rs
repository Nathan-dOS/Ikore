//! What Nathan asked for after opening the demonstration of 4A and 4B (2026-12-22): the names of
//! the links only under the pointer, a pipeline alone on its canvas, and the menu of branches.

use gpui::{Focusable, Modifiers, VisualTestContext, point, px, size};

use crate::app_model::{AppModel, AppView};
use crate::pipelines_v4::PipelinesZoom;
use crate::sky::BranchChoice;

fn demo(cx: &mut gpui::TestAppContext) -> (gpui::Entity<AppModel>, &mut VisualTestContext) {
    let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    model.update(visual, |m, cx| {
        crate::visual_qa::seed_offline_shell_fixture(m, cx);
        m.select_view(AppView::Agents, cx);
    });
    visual.run_until_parked();
    model.update(visual, |m, _| m.pipelines_v4.finish_flight());
    (model, visual)
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let bounds = visual.debug_bounds(selector).expect(selector);
    visual.simulate_click(bounds.center(), Modifiers::default());
    visual.run_until_parked();
}

#[gpui::test]
fn a_link_says_its_name_only_under_the_pointer(cx: &mut gpui::TestAppContext) {
    let (model, visual) = demo(cx);
    assert!(visual.debug_bounds("pipelines-link-name").is_none());
    let from = visual.debug_bounds("pipeline-tile:create-feature").unwrap();
    let to = visual.debug_bounds("pipeline-tile:implementation").unwrap();
    let on_the_line = point((from.right() + to.left()) * 0.5, from.center().y);
    visual.simulate_mouse_move(on_the_line, None, Modifiers::default());
    visual.run_until_parked();
    let name = visual.debug_bounds("pipelines-link-name").unwrap();
    assert!((name.center().x - on_the_line.x).abs() < px(2.0));
    assert!(name.top() > on_the_line.y, "the name covers its line");
    let hovered = |m: &AppModel| {
        let index = m.pipelines_v4.stage.hovered_link?;
        Some(m.pipelines_v4.inter_arrows[index].label.clone())
    };
    model.read_with(visual, |m, _| {
        assert_eq!(hovered(m).as_deref(), Some("feature created"));
    });

    visual.simulate_mouse_move(from.center(), None, Modifiers::default());
    visual.run_until_parked();
    model.read_with(visual, |m, _| assert_eq!(hovered(m), None));
}

#[gpui::test]
fn a_pipeline_in_focus_is_alone_and_nothing_done_by_hand_leaves_it(cx: &mut gpui::TestAppContext) {
    let (model, visual) = demo(cx);
    let everyone = model.read_with(visual, |m, _| m.pipelines_v4.placed_tiles().len());
    assert!(everyone > 1);
    model.update(visual, |m, cx| {
        m.open_pipeline_in_v4("implementation".into(), None, cx);
        m.pipelines_v4.finish_flight();
    });
    visual.run_until_parked();
    let alone = |m: &AppModel| {
        let placed = m.pipelines_v4.placed_tiles();
        placed.len() == 1 && placed[0].id == "implementation"
    };
    model.update(visual, |m, cx| {
        assert!(alone(m));
        let entered = m.pipelines_v4.stage.camera.k;

        // As far out as it goes: a good look from far, still this pipeline.
        for _ in 0..60 {
            m.zoom_pipelines_canvas(0.8, None, cx);
        }
        let far = m.pipelines_v4.stage.camera.k;
        assert!(far < entered * 0.8, "{far} is hardly out of {entered}");
        assert!(alone(m));
        assert!(matches!(
            m.pipelines_v4.zoom,
            PipelinesZoom::InsidePipeline { .. }
        ));

        // Dragged as far as the hand goes, it stays in sight.
        let [width, height] = m.pipelines_v4.stage.size();
        for (dx, dy) in [
            (-9_000.0, 0.0),
            (9_000.0, 0.0),
            (0.0, -9_000.0),
            (0.0, 9_000.0),
        ] {
            let event = gpui::ScrollWheelEvent {
                delta: gpui::ScrollDelta::Pixels(point(px(dx), px(dy))),
                ..Default::default()
            };
            m.scroll_pipelines_canvas(&event, cx);
            assert!(alone(m), "lost after {dx}, {dy}");
            let seen = m.pipelines_v4.placed_tiles()[0].rect;
            assert!(seen.x < width && seen.right() > 0.0);
            assert!(seen.y < height && seen.bottom() > 0.0);
        }

        // The way back is asked for: Esc, `Overview` or the line at the top.
        m.zoom_out_pipelines_v4(cx);
        m.pipelines_v4.finish_flight();
    });
    visual.run_until_parked();
    model.read_with(visual, |m, _| {
        assert_eq!(m.pipelines_v4.zoom, PipelinesZoom::Overview);
        assert_eq!(m.pipelines_v4.placed_tiles().len(), everyone);
    });
}

#[gpui::test]
fn the_branch_menu_finds_a_branch_or_names_a_new_one(cx: &mut gpui::TestAppContext) {
    let (model, visual) = demo(cx);
    click(visual, "topline-branch");
    let anchor = visual.debug_bounds("topline-branch").unwrap();
    let menu = visual.debug_bounds("sky-branch-dropdown").unwrap();
    assert!(menu.top() >= anchor.bottom(), "the menu covers its branch");
    assert!(menu.left() <= anchor.left() && menu.right() > anchor.right());
    let choices = |m: &AppModel| m.sky.branch_switcher.choices();
    model.read_with(visual, |m, _| {
        assert_eq!(choices(m)[0], BranchChoice::Local("main".into()));
        assert!(choices(m).contains(&BranchChoice::Remote("origin/main".into())));
        let new = |choice: &BranchChoice| matches!(choice, BranchChoice::Create(_));
        assert!(!choices(m).iter().any(new));
    });

    // The field has the keyboard as soon as the menu opens, and gives it back when it closes.
    let field = model.read_with(visual, |m, cx| {
        let input = m.sky.branch_switcher.new_branch_input.as_ref().unwrap();
        input.read(cx).focus_handle(cx)
    });
    assert!(visual.update(|window, _| field.is_focused(window)));
    visual.simulate_input("canvas");
    visual.run_until_parked();
    model.read_with(visual, |m, _| {
        assert_eq!(
            choices(m),
            [
                BranchChoice::Local("feat/canvas-zoom".into()),
                BranchChoice::Create("canvas".into()),
            ]
        );
    });
    visual.simulate_input(" of  mine");
    visual.run_until_parked();
    model.read_with(visual, |m, _| {
        assert_eq!(choices(m), [BranchChoice::Create("canvas-of-mine".into())]);
    });
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    model.read_with(visual, |m, _| {
        assert!(!m.sky.branch_switcher.dropdown_open);
        // Esc closed the menu and nothing behind it.
        assert_eq!(m.active_view(), AppView::Agents);
    });
    visual.update(|window, cx| {
        assert!(!field.is_focused(window));
        assert!(
            window.focused(cx).is_some(),
            "the shortcuts went with the menu"
        );
    });

    // The branch in the line opens and closes the menu.
    click(visual, "topline-branch");
    assert!(model.read_with(visual, |m, _| m.sky.branch_switcher.dropdown_open));
    click(visual, "topline-branch");
    assert!(!model.read_with(visual, |m, _| m.sky.branch_switcher.dropdown_open));
}

#[gpui::test]
fn appearance_canvas_keeps_the_camera_bounds_and_link_hit_area(cx: &mut gpui::TestAppContext) {
    let _theme = crate::theme::ThemeTestGuard::new();
    let (model, visual) = demo(cx);
    let bounds = |visual: &mut VisualTestContext| {
        [
            "pipeline-tile:create-feature",
            "pipeline-tile:implementation",
        ]
        .map(|id| visual.debug_bounds(id).unwrap())
    };
    let tiles = bounds(visual);
    let zoom = model.read_with(visual, |m, _| m.pipelines_v4.stage.camera.k);
    let between = point(
        (tiles[0].right() + tiles[1].left()) * 0.5,
        tiles[0].center().y,
    );
    for profile in &crate::appearance::profiles::PROFILES {
        for mode in [
            crate::theme::ThemeMode::Dark,
            crate::theme::ThemeMode::Light,
        ] {
            let look = crate::appearance::profiles::Look { profile, mode };
            visual.update(|_, cx| crate::appearance::service::show_for_qa(look, cx));
            model.update(visual, |_, cx| cx.notify());
            visual.run_until_parked();
            assert_eq!(bounds(visual), tiles, "{}", look.label());
            visual.simulate_mouse_move(between, None, Modifiers::none());
            visual.run_until_parked();
            model.read_with(visual, |m, _| {
                assert_eq!(m.pipelines_v4.stage.camera.k, zoom);
                let index = m.pipelines_v4.stage.hovered_link.expect("hit on link");
                assert_eq!(m.pipelines_v4.inter_arrows[index].label, "feature created");
            });
            visual.simulate_mouse_move(tiles[1].center(), None, Modifiers::none());
            visual.run_until_parked();
            assert!(model.read_with(visual, |m, _| m.pipelines_v4.stage.hovered_link.is_none()));
        }
    }
}

#[gpui::test]
fn appearance_unselected_block_jumps_do_not_capture_ghost_clicks(cx: &mut gpui::TestAppContext) {
    let _theme = crate::theme::ThemeTestGuard::new();
    let (model, visual) = demo(cx);
    visual.update(|_, cx| {
        crate::appearance::service::show_for_qa(
            crate::appearance::profiles::Look {
                profile: &crate::appearance::profiles::PROFILES[0],
                mode: crate::theme::ThemeMode::Light,
            },
            cx,
        );
    });
    model.update(visual, |m, cx| {
        m.seed_pipelines_demo(false, cx);
        m.open_pipeline_in_v4("implementation".into(), Some("exec-43".into()), cx);
        m.pipelines_v4.finish_flight();
    });
    visual.run_until_parked();

    let block = visual
        .debug_bounds("pipeline-node:implementation:code")
        .expect("pipeline-node:implementation:code");
    // The jump strip sits 21 px above the top-right edge of the block, outside the block's group.
    let above_block = visual
        .debug_bounds("node-jump-logs:code")
        .map(|b| b.center())
        .unwrap_or_else(|| point(block.right() - px(68.0), block.top() - px(12.0)));

    // Clicking above an unselected, unhovered block must NOT ghost-jump to Logs.
    visual.simulate_click(above_block, Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Agents,
        "invisible jump button above unselected block captured a ghost click"
    );

    // Selecting the block makes its jump controls visible and clickable.
    model.update(visual, |m, cx| {
        m.open_v4_agent_inspector("implementation".into(), "code".into(), None, cx);
    });
    visual.run_until_parked();
    let jump = visual
        .debug_bounds("node-jump-logs:code")
        .expect("selected block should show its jump button");
    visual.simulate_click(jump.center(), Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        model.read_with(visual, |m, _| m.active_view()),
        AppView::Logs
    );
}
