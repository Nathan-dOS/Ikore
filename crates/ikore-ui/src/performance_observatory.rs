//! The Observatory at the scale of `ADR-039`: 10,000 notes. The Sky under the wheel and under the
//! pointer, a note that opens and gives the place back, its Stars, what an execution read, the
//! search a letter at a time, one type of note, another branch and another project.

use std::time::Instant;

use gpui::{Context, point};

use crate::app_model::{AppModel, AppView};
use crate::observatory_v4::chart::{Kind, RegionId};
use crate::observatory_v4::demo::{Loading, MANY_NOTES, PROJECT, RUN, STORE, ZOOM};

/// Frames of each act.
const ACT: u64 = 60;

/// In memory only: nothing runs, and the real core is put aside.
pub(crate) fn apply(model: &mut AppModel, frame: u64, cx: &mut Context<AppModel>) -> usize {
    if frame == 0 {
        let core = model.detach_core(cx);
        if let Some(probe) = &mut model.performance_probe {
            probe.keep_core(core);
        }
        crate::visual_qa::seed_offline_shell_fixture(model, cx);
        model.projects_sidebar.open = true;
        model.set_context_rail_collapsed(false, cx);
        model.seed_observatory_demo(MANY_NOTES, Loading::Stars, cx);
        // What is drawn is measured, and not how a galaxy is made: that happens off this thread.
        if let Some(demo) = &model.observatory_v4.demo {
            for (project, branch) in [(PROJECT, None), (PROJECT, Some(ZOOM)), (STORE, None)] {
                demo.galaxy(project, branch);
            }
        }
        model.select_view(AppView::Vault, cx);
    }
    let start = frame.is_multiple_of(ACT);
    let part = (frame % ACT) as f32 / ACT as f32;
    let at = Instant::now();
    let area = model.observatory_v4.bounds.get();
    let screen = model.observatory_v4.screen();
    match (frame / ACT) % 8 {
        // Closer and closer, and back.
        0 => {
            if start {
                model.see_whole_sky(cx);
            }
            let factor = if part < 0.5 { 1.13 } else { 1.0 / 1.13 };
            model
                .observatory_v4
                .zoom_by(factor, Some([screen[0] * 0.42, screen[1] * 0.4]));
        }
        // The pointer over the notes of a region, whose Lines light up.
        1 => {
            if start {
                model.observatory_v4.go_to_region(RegionId::Top(1), at);
            }
            let across = point(
                area.size.width * (0.15 + 0.7 * part),
                area.size.height * (0.5 + 0.3 * (part * 19.0).sin()),
            );
            model.point_at_sky(area.origin + across, cx);
        }
        // A note opens, its Stars light up, and the camera gives the place back.
        2 | 3 => {
            let count = model
                .observatory_v4
                .galaxy
                .as_ref()
                .map_or(1, |galaxy| galaxy.notes.len());
            if start {
                model.open_sky_note((frame as usize * 37) % count, cx);
            } else if frame % ACT == 34 {
                model.choose_sky_star(Some(0), cx);
            } else if frame % ACT == 40 {
                model.leave_sky_note(cx);
            }
        }
        // What an execution read lights up in order.
        4 => {
            if start || frame % ACT == ACT - 1 {
                model.toggle_sky_reading(RUN, cx);
            }
        }
        // The search a letter at a time, and then one type of note.
        5 => {
            if start {
                model.see_whole_sky(cx);
            }
            let words = "quota reset";
            let length = (frame % ACT) as usize / 4;
            if frame.is_multiple_of(4) && length <= words.len() {
                model.observatory_v4.look_for(&words[..length]);
            }
            if frame % ACT == 52 {
                model.observatory_v4.look_for("");
                model.toggle_sky_kind(Kind::Contract, cx);
            }
        }
        // Another branch, and back.
        6 => {
            if start {
                model.toggle_sky_kind(Kind::Contract, cx);
                model.inspected_branch = Some(ZOOM.into());
            } else if frame % ACT == ACT / 2 {
                model.inspected_branch = None;
            }
        }
        // Another project, and back.
        _ => {
            if start || frame % ACT == ACT / 2 {
                let to = if start { STORE } else { PROJECT };
                model.workspace.update(cx, |workspace, _| {
                    workspace.project_id = Some(to.into());
                });
            }
        }
    }
    cx.notify();
    3
}
