//! The Forge at the scale of `ADR-039`: 63 features and 433 tasks. The board under the wheel and
//! under a card that is dragged, a card that grows and folds, a feature that changes wave, the
//! tasks, the map under the pointer, a journey and the page of a break.

use gpui::{Context, point, px};

use crate::app_model::{AppModel, AppView};
use crate::forge_v4::acts::Act;
use crate::forge_v4::demo::{INSTANT, ZOOM};
use crate::forge_v4::desk::Column;
use crate::forge_v4::{Hold, Look, Place};

/// Frames of each act.
const ACT: u64 = 40;

/// In memory only: nothing runs, and the real core is put aside.
pub(crate) fn apply(model: &mut AppModel, frame: u64, cx: &mut Context<AppModel>) -> usize {
    if frame == 0 {
        let core = model.detach_core(cx);
        if let Some(probe) = &mut model.performance_probe {
            probe.keep_core(core);
        }
        crate::visual_qa::seed_offline_shell_fixture(model, cx);
        model.projects_sidebar.open = false;
        model.set_context_rail_collapsed(false, cx);
        model.seed_forge_demo(true, cx);
        model.select_view(AppView::Forge, cx);
    }
    let start = frame.is_multiple_of(ACT);
    let part = (frame % ACT) as f32 / ACT as f32;
    match (frame / ACT) % 8 {
        // One column after the other goes down under the wheel, 56 px at each frame.
        0 => {
            if start {
                model.forge_v4.place = Place::Deliveries;
                model.look_in_forge(Look::Board, cx);
            }
            let (column, step) = ((frame % ACT) / 8, (frame % 8) as f32);
            if let Some(column) = model.forge_v4.columns.get(column as usize) {
                column.set_offset(point(px(0.0), px(-56.0 * step)));
            }
        }
        // A card goes over the columns, and its place opens under it.
        1 => {
            for column in &model.forge_v4.columns {
                column.set_offset(point(px(0.0), px(0.0)));
            }
            let over = [Column::Arriving, Column::Next, Column::Later][(frame as usize / 6) % 3];
            model.forge_v4.hold = Some(Hold {
                feature: "f-nebula".into(),
                over: Some((over, (frame as usize / 2) % 8)),
            });
        }
        // It is dropped: every card that has to moves out of its way.
        2 => {
            model.forge_v4.hold = None;
            if frame.is_multiple_of(20) {
                let up = (frame / 20).is_multiple_of(2);
                model.do_in_forge(
                    Act::Place {
                        feature: "f-nebula".into(),
                        wave: ikore_core::feature_forge::Wave::Next.into(),
                        before: Some(if up { "f-log" } else { "f-05" }.into()),
                    },
                    cx,
                );
            }
        }
        // A card grows until it is its page, and folds back.
        3 => {
            if start {
                model.open_forge_feature(ZOOM, cx);
            } else if frame % ACT == ACT - 6 {
                model.settle_forge();
                model.leave_in_forge(cx);
            }
        }
        // Every task, with the wheel.
        4 => {
            if start {
                model.settle_forge();
                model.look_in_forge(Look::Tasks, cx);
            }
            let row = (part * 300.0) as usize;
            model
                .forge_v4
                .task_scroll
                .scroll_to_item(row, gpui::ScrollStrategy::Top);
        }
        // The pointer goes over the map, and each feature lights its whole way.
        5 => {
            if start {
                model.look_in_forge(Look::Map, cx);
            }
            if frame.is_multiple_of(3) {
                let cards = &model.forge_v4.desk.cards;
                let lit = cards[(frame as usize / 3) % cards.len()].id.clone();
                model.forge_v4.hover = Some(lit);
            }
        }
        // A journey opens, and goes from step to step.
        6 => {
            if start {
                model.forge_v4.hover = None;
                model.look_in_forge(Look::Board, cx);
                model.open_creation(INSTANT, None, cx);
            } else if frame.is_multiple_of(10) {
                model.go_to_step((frame as usize / 10) % 6, cx);
            }
        }
        // The page of a break, under the wheel.
        _ => {
            if start {
                model.go_to_step(crate::forge_v4::steps::ASSESSMENT, cx);
                model.do_in_forge(
                    Act::Analyse {
                        creation: INSTANT.into(),
                        assessment: 1,
                        rule: "R-07".into(),
                    },
                    cx,
                );
                model.open_rupture("R-07", false, cx);
            }
            model
                .forge_v4
                .step_scroll
                .set_offset(point(px(0.0), px(-1300.0 * part)));
        }
    }
    cx.notify();
    3
}
