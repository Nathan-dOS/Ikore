//! Notes at the scale of `ADR-039`: twelve projects and about 170 notes. The wall under the wheel,
//! the filters that bring the cards back, a card that grows into its page and folds again,
//! "Review new", the search a letter at a time, a capture typed and spoken, the panel going through
//! its tabs, and the archived notes opened.

use gpui::{Context, ListOffset, px};
use ikore_core::companion_notes::NoteTag;
use ikore_core::voice::Dictation;

use crate::app_model::{AppModel, AppView};
use crate::notes_v4::{NotesAction, PanelTab, Verdict};

/// Frames of each act.
const ACT: u64 = 45;
const ACTS: u64 = 8;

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
        model.seed_notes_demo(true, cx);
        model.select_view(AppView::Notes, cx);
    }
    let start = frame.is_multiple_of(ACT);
    let at = frame % ACT;
    let part = at as f32 / ACT as f32;
    match (frame / ACT) % ACTS {
        // The wall under the wheel.
        0 => {
            let rows = model.notes.rows.len();
            model.notes.wall.scroll_to(ListOffset {
                item_ix: (part * rows as f32) as usize,
                offset_in_item: px(part * 40.0),
            });
        }
        // Filters that bring the cards back in order.
        1 => {
            if at.is_multiple_of(9) {
                match at / 9 {
                    0 => model.filter_notes(Some("proj-store".into()), cx),
                    1 => model.filter_notes(None, cx),
                    2 => model.notes_action(NotesAction::ToggleTag(NoteTag::UiUx), cx),
                    3 => model.notes_action(NotesAction::ClearFilters, cx),
                    _ => {}
                }
            }
        }
        // A card grows into its page, which scrolls, and folds back.
        2 => {
            if start {
                model.notes.wall.scroll_to(Default::default());
            }
            if at == 4 {
                let note = if (frame / ACT / ACTS).is_multiple_of(2) {
                    "n1"
                } else {
                    "n8"
                };
                model.open_note(note, cx);
            }
            if at == 30 {
                model.close_note(cx);
            }
        }
        // "Review new", one decision after the other.
        3 => {
            if at == 2 {
                model.start_review(cx);
            }
            if at > 2 && at.is_multiple_of(9) {
                let verdict = [Verdict::Keep, Verdict::Pin, Verdict::Archive, Verdict::Keep]
                    [(at / 9) as usize % 4];
                model.notes_action(NotesAction::Decide(verdict), cx);
            }
            if at + 1 == ACT {
                model.leave_review(cx);
            }
        }
        // The search a letter at a time over every note.
        4 => {
            let words =
                ["pulsa\u{e7}\u{f5}es", "tooltip", "zoom"][(frame / ACT / ACTS) as usize % 3];
            if at.is_multiple_of(4) {
                let length = (at / 4) as usize;
                let typed: String = words.chars().take(length).collect();
                model
                    .notes
                    .search
                    .clone()
                    .update(cx, |input, cx| input.set_value(typed, cx));
            }
            if at + 1 == ACT {
                model.clear_note_search(cx);
            }
        }
        // A capture typed, then spoken: the card enters, the microphone pulses.
        5 => {
            if at.is_multiple_of(3) && at < 24 {
                let typed: String = "uma ideia nova".chars().take((at / 3) as usize).collect();
                model
                    .notes
                    .capture
                    .clone()
                    .update(cx, |input, cx| input.set_value(typed, cx));
            }
            if at == 24 {
                model.notes_action(NotesAction::Capture, cx);
            }
            if let Some(status) = &mut model.voice_status {
                status.dictation = if at < 30 {
                    Dictation::Recording
                } else if at + 1 < ACT {
                    Dictation::Transcribing
                } else {
                    Dictation::Idle
                };
                cx.notify();
            }
        }
        // The panel over a note, and its tabs.
        6 => {
            if start {
                model.open_note("n2", cx);
            }
            if at.is_multiple_of(10) {
                let tab = if (at / 10).is_multiple_of(2) {
                    PanelTab::Scribe
                } else {
                    PanelTab::Note
                };
                model.notes_action(NotesAction::PanelTab(tab), cx);
            }
            if at == 20 {
                crate::notes_v4::demo::refine_now(model, "n2", "Deixe a nota mais curta", cx);
            }
            if at + 1 == ACT {
                model.close_note(cx);
            }
        }
        // The archived notes, opened and read to the end.
        _ => {
            if start {
                model.notes_action(NotesAction::ToggleArchived, cx);
            }
            let rows = model.notes.rows.len();
            model.notes.wall.scroll_to(ListOffset {
                item_ix: rows.saturating_sub((1.0 + (1.0 - part) * 8.0) as usize),
                offset_in_item: px(0.0),
            });
            if at + 1 == ACT {
                model.notes_action(NotesAction::ToggleArchived, cx);
                model.notes.wall.scroll_to(Default::default());
            }
        }
    }
    cx.notify();
    // The three streams the gate counts: the wall, the panel and the status bar.
    3
}
