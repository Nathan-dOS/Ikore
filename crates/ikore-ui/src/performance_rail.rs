//! The rail and the quota rings under a pointer that never rests (`4F`). The numbers of the quota
//! change here; the pointer comes from outside, through the same messages the system sends:
//! `benchmark-ui-latency.ps1` walks it down the rail and over the rings while this is measured.

use gpui::Context;

use crate::app_model::{AppModel, AppView};

/// Frames between one number and the next: each slide of 400 ms ends before another starts.
const CHANGE: u64 = 60;
/// Frames between one card and the next, each with its bars coming down.
const CARD: u64 = 110;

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
        model.seed_home_demo(false, cx);
        model.select_view(AppView::Home, cx);
    }
    if frame.is_multiple_of(CHANGE) {
        let left = 41.0 - (frame / CHANGE % 6) as f64 * 7.0;
        model.quota.overview = Some(crate::quota_ring::gallery::demo(left));
    }
    if frame.is_multiple_of(CARD) {
        use ikore_core::terminals::CliBackend::{Antigravity, Claude, Codex};
        let next = [Claude, Antigravity, Codex][(frame / CARD % 3) as usize];
        model.open_quota_card(next, cx);
    }
    3
}
