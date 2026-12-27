//! The Home at the scale of `ADR-039`: 12 projects with a day of runs and 16 things that wait. It
//! arrives, the pointer goes over the pulses, answers go one after the other, one project is
//! chosen, the charts open and a pulse grows into another screen and back.

use std::time::Instant;

use gpui::{Context, point, px};

use crate::app_model::{AppModel, AppView};
use crate::home_v4::{Chart, Hover, Tab};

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
        model.seed_home_demo(true, cx);
        model.select_view(AppView::Home, cx);
    }
    let start = frame.is_multiple_of(ACT);
    match (frame / ACT) % 7 {
        // Everything arrives, while the probe warms up.
        0 => {
            if start && frame > 0 {
                model.home_v4.arrived = Some(Instant::now());
            }
        }
        // The pointer goes over the pulses of every project, one after the other.
        1 => {
            if frame.is_multiple_of(4) {
                let state = &mut model.home_v4;
                let project = &state.projects[(frame as usize / 4) % state.projects.len()];
                let runs = &project.pulses.runs;
                let run = &runs[runs.len() - 1 - (frame as usize / 4) % runs.len().min(4)];
                state.hover = Some(Hover {
                    project: project.id.clone(),
                    run: run.data.id.clone(),
                    at: point(px(520.0 + (frame % ACT) as f32 * 4.0), px(560.0)),
                });
            }
        }
        // Answers: each one leaves, and the next one opens.
        2 => {
            model.home_v4.hover = None;
            if frame.is_multiple_of(20) {
                model.answer_first_for_benchmark(cx);
            }
        }
        // The page moves under the wheel.
        3 => {
            let down = (frame % ACT) as f32 / ACT as f32;
            model
                .home_v4
                .scroll
                .set_offset(point(px(0.0), px(-900.0 * down)));
        }
        // The charts of the week.
        4 => {
            if start {
                model.show_home_chart(Some(Chart::Tokens), cx);
            }
        }
        // One project, and all of them again.
        5 => {
            if start {
                let first = model.home_v4.projects.first().map(|first| first.id.clone());
                model.filter_home(first, cx);
            } else if frame % ACT == ACT / 2 {
                model.filter_home(None, cx);
            }
        }
        // The screen it came from folds into the thing.
        _ => {
            if start {
                model.home_v4.tab = Tab::Item;
                model.fold_for_benchmark(cx);
            }
        }
    }
    cx.notify();
    3
}
