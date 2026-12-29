//! `Pulsations` at the scale of `ADR-039`: 16 pipelines with about 600 runs, under the pointer
//! with its cascade, moved in time, turned into the map, and with the replay playing.

use std::time::Instant;

use gpui::Context;

use crate::app_model::{AppModel, AppView};
use crate::pulsations_v4::timeline::Preset;
use crate::pulsations_v4::{Hover, Level, PulseView};

/// Frames of each act.
const ACT: u64 = 30;

/// In memory only: nothing runs, and the real core is put aside.
pub(crate) fn apply(model: &mut AppModel, frame: u64, cx: &mut Context<AppModel>) -> usize {
    if frame == 0 {
        let core = model.detach_core(cx);
        if let Some(probe) = &mut model.performance_probe {
            probe.keep_core(core);
        }
        model.seed_pulsations_demo(true, cx);
        model.select_view(AppView::Pulsations, cx);
    }
    let at = Instant::now();
    let state = &mut model.pulsations_v4;
    let start = frame.is_multiple_of(ACT);
    match (frame / ACT) % 8 {
        // The sweep that opens the lanes, while the probe warms up.
        0 => {}
        // The pointer goes over the week, and each pulse lights its cascade.
        1 => {
            let count = state.pulses.runs.len();
            let run = (frame as usize * 37) % count.max(1);
            if frame.is_multiple_of(6) {
                state.point_for_benchmark(Hover::Run(run), at);
            }
        }
        // The time comes closer and slides, with every cascade of a day.
        2 => {
            if start {
                model.fly_to_preset(Some(Preset::Day), cx);
            } else if frame.is_multiple_of(3) {
                model.zoom_time(if frame.is_multiple_of(2) { 0.97 } else { 1.02 }, None, cx);
            }
        }
        // A long pulse turns into the map.
        3 => {
            if start {
                let pulses = &state.pulses;
                let longest = pulses.pulses.iter().max_by_key(|pulse| pulse.runs.len());
                if let Some(pulse) = longest {
                    let id = pulses.runs[pulse.root].data.id.clone();
                    state.pulse_view = PulseView::Map;
                    state.open_for_benchmark(id, at);
                }
            }
        }
        // The replay plays on the map, with its comets.
        4 => {
            if start {
                model.pulsations_v4.settle();
                model.toggle_replay(cx);
            }
        }
        // The same replay on the trace.
        5 => {
            if start {
                model.set_pulse_view(PulseView::Trace, cx);
            }
        }
        // A pipeline opens into its drawing.
        6 => {
            if start {
                state.settle();
                if let Level::Pulse(id) = state.level.clone() {
                    model.go_in_pulsations(Level::Inside(id), cx);
                }
            }
        }
        // And the last runs of the busiest one as a grid.
        _ => {
            if start {
                state.steps = state.path(&Level::Lanes);
                state.settle();
                model.go_in_pulsations(Level::Grid("implementation".into()), cx);
            }
            if frame % ACT == ACT - 1 {
                let state = &mut model.pulsations_v4;
                state.steps = state.path(&Level::Lanes);
                state.settle();
            }
        }
    }
    cx.notify();
    3
}
