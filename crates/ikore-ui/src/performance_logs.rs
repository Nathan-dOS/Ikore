//! The Logs at the scale of `ADR-039`: 793 runs, 5,660 events and an output past five thousand
//! lines. The explorer under the wheel and under the pointer on the histogram, a pattern that
//! opens, a row that grows into its run, the blocks and the tape, the replay, the recorded
//! terminal and the whole output in the panel.

use gpui::{Context, ListOffset, ScrollStrategy, point, px};

use crate::app_model::{AppModel, AppView};
use crate::logs_v4::data::{Body, Level, Scope};
use crate::logs_v4::{Hover, Mode, Surface};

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
        model.seed_logs_demo(true, cx);
        model.select_view(AppView::Logs, cx);
    }
    let start = frame.is_multiple_of(ACT);
    let part = (frame % ACT) as f32 / ACT as f32;
    match (frame / ACT) % 8 {
        // Every event, under the wheel.
        0 => {
            if start {
                model.fold_log(cx);
                model.set_log_scope(Scope::Everything, cx);
                model.set_log_mode(Mode::Events, cx);
                model.logs_v4.shown_events = 5_000;
                model.refresh_explorer();
            }
            model.logs_v4.explore_list.scroll_to(ListOffset {
                item_ix: (part * 900.0) as usize,
                offset_in_item: px(0.0),
            });
        }
        // The pointer goes over the hours of the week.
        1 => {
            if start {
                model.set_log_scope(Scope::Problems, cx);
                model.set_log_mode(Mode::Patterns, cx);
            }
            // Words written in the search, a letter at a time, over the whole week.
            if frame.is_multiple_of(8) {
                let words = "cargo test";
                let length = (frame % ACT) as usize / 4;
                model.logs_v4.filters.query = words[..length.min(words.len())].to_owned();
                model.filters_changed(cx);
            }
            model.logs_v4.hover = Some(Hover::Hour((part * 168.0) as usize));
            let area = model.logs_v4.hours_bounds.get();
            model.logs_v4.pointer = area.origin + point(area.size.width * part, px(50.0));
        }
        // A pattern opens and closes.
        2 => {
            model.logs_v4.hover = None;
            if start {
                model.logs_v4.filters.query.clear();
                model.filters_changed(cx);
            }
            if frame.is_multiple_of(10) {
                let key = model
                    .logs_v4
                    .explorer
                    .patterns
                    .get((frame as usize / 10) % 4)
                    .map(|pattern| pattern.key.clone());
                if let Some(key) = key {
                    model.toggle_log_pattern(&key, cx);
                }
            }
        }
        // A row grows into its run and folds back.
        3 => {
            if start {
                model.open_log(crate::logs_v4::demo::FAILED, None, None, cx);
            } else if frame % ACT == ACT / 2 {
                model.close_log(cx);
            } else if frame % ACT == ACT - 6 {
                model.open_log(crate::logs_v4::demo::FAILED, None, None, cx);
            }
        }
        // The blocks of the run under the wheel, with the pointer over the tape.
        4 => {
            if start {
                model.open_log(crate::logs_v4::demo::FAILED, None, None, cx);
                model.settle_logs();
            }
            let rows = model.logs_v4.rows.len().max(1);
            model.logs_v4.blocks_list.scroll_to(ListOffset {
                item_ix: (frame as usize / 3) % rows,
                offset_in_item: px((frame % 3) as f32 * 20.0),
            });
            let hovered = model.logs_v4.run().and_then(|run| {
                run.blocks
                    .get((frame as usize / 5) % run.blocks.len().max(1))
                    .map(|block| block.key)
            });
            model.logs_v4.hover = hovered.map(Hover::Step);
        }
        // The replay goes through the run.
        5 => {
            if start {
                model.logs_v4.hover = None;
                model.logs_v4.cursor = None;
                model.play_log(cx);
            }
        }
        // The recorded terminal, and the whole output of the tests in the panel.
        6 => {
            if start {
                model.logs_v4.playing = None;
                model.logs_v4.cursor = None;
                model.set_log_surface(Surface::Terminal, cx);
                let full = model.logs_v4.run().and_then(|run| {
                    run.blocks
                        .iter()
                        .find(|block| {
                            block.level == Level::Error && matches!(block.body, Body::Big(_))
                        })
                        .map(|block| block.key)
                });
                if let Some(key) = full {
                    model.open_full_output(key, cx);
                }
            }
            model
                .logs_v4
                .term_scroll
                .scroll_to_item((part * 4_000.0) as usize, ScrollStrategy::Top);
            model
                .logs_v4
                .full_scroll
                .scroll_to_item((part * 4_800.0) as usize, ScrollStrategy::Top);
        }
        // From a run to the next of the same agent.
        _ => {
            if start {
                model.set_log_surface(Surface::Blocks, cx);
                model.logs_v4.full_output = false;
            }
            if frame.is_multiple_of(14) {
                let direction = if (frame / 14).is_multiple_of(2) {
                    -1
                } else {
                    1
                };
                model.step_log_run(direction, cx);
            }
        }
    }
    cx.notify();
    3
}
