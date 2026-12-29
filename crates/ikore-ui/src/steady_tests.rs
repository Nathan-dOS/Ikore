#![allow(
    clippy::unwrap_used,
    reason = "Interface tests fail at once when an element is not on screen"
)]
//! A column whose first section grows, seen from its second one.

use gpui::{
    Context, Entity, InteractiveElement as _, Modifiers, ParentElement as _, Render, ScrollDelta,
    ScrollWheelEvent, Styled as _, TestAppContext, VisualTestContext, div, point, size,
};

use super::*;

struct Page {
    page: &'static str,
    rows: Vec<usize>,
    under: f32,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.iter().map(|row| {
            let name = format!("row:{row}");
            div()
                .debug_selector({
                    let name = name.clone();
                    move || name
                })
                .flex_shrink_0()
                .h(px(20.0))
                .child(mark(name))
        });
        div().size_full().child(steady(
            "column",
            self.page,
            div()
                .id("column-scroll")
                .debug_selector(|| "column".into())
                .size_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .child(div().flex_shrink_0().h(px(40.0)).child(mark("head")))
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .child(mark("reads"))
                        .children(rows),
                )
                .child(
                    div()
                        .debug_selector(|| "under".into())
                        .flex_shrink_0()
                        .h(px(self.under))
                        .child(mark("under")),
                ),
        ))
    }
}

fn open(cx: &mut TestAppContext, rows: usize) -> (Entity<Page>, &mut VisualTestContext) {
    let (page, visual) = cx.add_window_view(|_, _| Page {
        page: "sky",
        rows: (0..rows).collect(),
        under: 600.0,
    });
    visual.simulate_resize(size(px(200.0), px(300.0)));
    visual.run_until_parked();
    (page, visual)
}

fn top(visual: &mut VisualTestContext, selector: &'static str) -> f32 {
    f32::from(visual.debug_bounds(selector).unwrap().top())
}

fn change(page: &Entity<Page>, visual: &mut VisualTestContext, change: impl FnOnce(&mut Page)) {
    page.update(visual, |page, cx| {
        change(page);
        cx.notify();
    });
    visual.run_until_parked();
}

fn look(visual: &mut VisualTestContext, y: f32) {
    visual.simulate_mouse_move(point(px(100.0), px(y)), None, Modifiers::default());
    visual.run_until_parked();
}

fn wheel(visual: &mut VisualTestContext, y: f32, by: f32) {
    visual.simulate_event(ScrollWheelEvent {
        position: point(px(100.0), px(y)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(by))),
        ..Default::default()
    });
    visual.run_until_parked();
}

#[gpui::test]
fn what_is_under_the_pointer_stays_while_lines_come_in_above(cx: &mut TestAppContext) {
    let (page, visual) = open(cx, 4);
    look(visual, 200.0);
    let before = top(visual, "under");
    for rows in 5..30 {
        change(&page, visual, |page| page.rows.push(rows));
        assert_eq!(top(visual, "under"), before, "{rows} rows");
    }
    // Several at once, and lines that go away, are the same.
    change(&page, visual, |page| page.rows.extend(100..107));
    assert_eq!(top(visual, "under"), before);
    change(&page, visual, |page| page.rows.truncate(20));
    assert_eq!(top(visual, "under"), before);
}

#[gpui::test]
fn it_still_holds_after_the_pointer_left_and_the_wheel_still_moves_it(cx: &mut TestAppContext) {
    let (page, visual) = open(cx, 4);
    look(visual, 200.0);
    wheel(visual, 200.0, -90.0);
    let before = top(visual, "under");
    assert_eq!(before, 30.0, "the wheel moved it");
    look(visual, 500.0);
    change(&page, visual, |page| page.rows.push(50));
    assert_eq!(top(visual, "under"), before);
    wheel(visual, 200.0, -10.0);
    assert_eq!(top(visual, "under"), before - 10.0);
}

#[gpui::test]
fn a_line_stays_when_another_comes_before_it(cx: &mut TestAppContext) {
    let (page, visual) = open(cx, 12);
    look(visual, 145.0);
    let before = top(visual, "row:5");
    change(&page, visual, |page| page.rows.insert(0, 90));
    assert_eq!(top(visual, "row:5"), before);
}

#[gpui::test]
fn the_top_just_grows_down_before_the_pointer_comes(cx: &mut TestAppContext) {
    let (page, visual) = open(cx, 4);
    change(&page, visual, |page| page.rows.push(50));
    assert_eq!(top(visual, "row:0"), 40.0);
    assert_eq!(top(visual, "under"), 140.0);
}

#[gpui::test]
fn another_page_begins_where_the_screen_puts_it(cx: &mut TestAppContext) {
    let (page, visual) = open(cx, 4);
    look(visual, 200.0);
    change(&page, visual, |page| {
        page.page = "note";
        page.rows = (0..9).collect();
    });
    assert_eq!(top(visual, "row:0"), 40.0);
    assert_eq!(top(visual, "under"), 220.0);
}
