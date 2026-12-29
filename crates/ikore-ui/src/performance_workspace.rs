//! The Workspace at the scale of `ADR-039`: more than 12,000 files and a source of 20,000 lines.
//! The tree under the wheel, the long source with its authorship, the search a letter at a time,
//! tabs and the way back, a page with a picture and a diagram, an agent writing, another branch
//! with the panel, the changes read together, a video that plays, and a PDF and a workbook with words
//! picked in them.

use gpui::{Context, ListOffset, ScrollStrategy, px};

use crate::app_model::AppModel;
use crate::workspace_v4::{FileKey, Group, PanelTab, demo, nav::Open};

/// Frames of each act.
const ACT: u64 = 45;
const ACTS: u64 = 11;
const LINES: usize = 20_000;
const LONG: &str = "bench/long.rs";

/// In memory only: nothing runs, and the real core is put aside.
pub(crate) fn apply(model: &mut AppModel, frame: u64, cx: &mut Context<AppModel>) -> usize {
    if frame == 0 {
        let core = model.detach_core(cx);
        if let Some(probe) = &mut model.performance_probe {
            probe.keep_core(core);
        }
        crate::visual_qa::seed_offline_shell_fixture(model, cx);
        model.seed_workspace_scale(long_source(), LONG, cx);
    }
    let start = frame.is_multiple_of(ACT);
    let at = (frame % ACT) as usize;
    let part = at as f32 / ACT as f32;
    match (frame / ACT) % ACTS {
        // The tree of every file under the wheel.
        0 => {
            let rows = model.workspace_v4.rows.len();
            model
                .workspace_v4
                .tree_scroll
                .scroll_to_item((part * rows as f32) as usize, ScrollStrategy::Top);
        }
        // A long source, with who wrote each line.
        1 => {
            if start {
                open(model, FileKey::project(LONG), cx);
            }
            if at == ACT as usize / 2 {
                model.workspace_v4.show_authors = !model.workspace_v4.show_authors;
            }
            model
                .workspace_v4
                .line_scroll
                .scroll_to_item((part * (LINES - 100) as f32) as usize, ScrollStrategy::Top);
        }
        // The search a letter at a time: files, symbols and words.
        2 => {
            let words = ["frame_0123", "@zoom_to", "#replay"][(frame / ACT / ACTS) as usize % 3];
            if at.is_multiple_of(4) {
                let length = (at / 4).min(words.len());
                let input = model.ws_search_input(cx);
                input.update(cx, |input, cx| input.set_value(&words[..length], cx));
                model.ws_look_for(words[..length].to_owned(), cx);
            }
            if at + 1 == ACT as usize {
                model.ws_clear_search(cx);
            }
        }
        // Tabs, links and the way back.
        3 => {
            if at.is_multiple_of(9) {
                let files = [
                    "README.md",
                    "crates/ikore-ui/src/canvas/camera.rs",
                    demo::ZOOM_NOTE,
                    "docs/canvas-guide.md",
                ];
                open(model, FileKey::project(files[(at / 9) % files.len()]), cx);
            }
            if at == 40 {
                model.ws_back(cx);
            }
        }
        // A page with a picture and a diagram, read from top to bottom.
        4 => {
            if start {
                open(model, FileKey::project("README.md"), cx);
            }
            if let Some((_, items, list)) = &model.workspace_v4.page_list {
                list.scroll_to(ListOffset {
                    item_ix: ((part * *items as f32) as usize).min(items.saturating_sub(1)),
                    offset_in_item: px(0.0),
                });
            }
        }
        // An agent writes, and the page follows.
        5 => {
            if start {
                open(model, FileKey::project(demo::LANES), cx);
                model.workspace_v4.follow = true;
            }
            if at.is_multiple_of(5) {
                model.ws_tick(cx);
            }
        }
        // Another branch and its diff, with the panel going through its tabs.
        6 => {
            if start {
                open(
                    model,
                    FileKey::project("crates/ikore-ui/src/canvas/camera.rs"),
                    cx,
                );
                model.ws_view_branch(Some("feat/canvas-zoom".into()), cx);
            }
            if at == 12 {
                model.ws_toggle_diff(cx);
            }
            if at.is_multiple_of(9) {
                model.workspace_v4.panel_tab = [
                    PanelTab::File,
                    PanelTab::Structure,
                    PanelTab::Agents,
                    PanelTab::History,
                ][(at / 9) % 4];
                if model.workspace_v4.panel_tab == PanelTab::History {
                    model.ws_history(cx);
                }
            }
            if at + 1 == ACT as usize {
                model.ws_view_branch(None, cx);
                model.workspace_v4.panel_tab = PanelTab::File;
            }
        }
        // The changes read together, and the groups of the box folding.
        7 => {
            if start {
                open(model, FileKey::changes(), cx);
            }
            if at.is_multiple_of(15) {
                model.ws_toggle_group(Group::MostUsed, cx);
            }
        }
        // A video that plays, with no sound, for two acts.
        8 => {
            if start {
                open(model, FileKey::project("assets/demo/camera-fly.mp4"), cx);
            }
            if at == 6 {
                model.ws_media_louder(-1.0, cx);
                model.ws_play(cx);
            }
        }
        9 => {}
        // The pages of a PDF, then the sheets of a workbook with everything in them picked.
        _ => {
            if start {
                open(model, FileKey::project("docs/manual.pdf"), cx);
            }
            if at.is_multiple_of(6) && at < 24 {
                model.ws_pdf_turn(at < 12, cx);
            }
            if at == 24 {
                open(model, FileKey::project("bench/budget.xlsx"), cx);
            }
            if at == 32 {
                model.ws_pick_all(cx);
            }
        }
    }
    cx.notify();
    3
}

fn open(model: &mut AppModel, key: FileKey, cx: &mut Context<AppModel>) {
    model.ws_open(
        key,
        Open {
            entrance: Some(crate::workspace_v4::Entrance::Open),
            remember: true,
            ..Open::default()
        },
        cx,
    );
}

fn long_source() -> Vec<u8> {
    let mut text = String::from("//! A long file of the latency gate.\n");
    for line in 0..LINES / 4 {
        text.push_str(&format!(
            "/// Block {line} of the board.\npub fn block_{line}(speed: f32) -> f32 {{\n    speed * {line}.0 // and a note of some length to shape\n}}\n"
        ));
    }
    text.into_bytes()
}
