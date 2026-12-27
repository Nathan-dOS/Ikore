//! The review of a checkpoint on a page of its own (`N48`, `N121`, `N122`, `N163`): the diff of
//! the run with who wrote each line, the notes by line, and the four answers.
//!
//! The page lies over the screen; nothing under it changes. A checkpoint of another project is a
//! visit: `Esc` takes the page away, and the developer is exactly where they were, with the same
//! zoom, selection and scroll.

pub(crate) mod covered;
pub(crate) mod lines;
pub(crate) mod page;
pub(crate) mod visit;

use std::collections::HashSet;
use std::time::Instant;

use gpui::{
    Context, Entity, FocusHandle, Focusable, ListAlignment, ListOffset, ListState, SharedString,
    Subscription, Task, Window, prelude::*, px,
};
use ikore_core::persistence_service::{
    CheckpointDecision, CheckpointNoteView, Need, NeedsYouItem, PersistenceService,
    PersistenceServiceError,
};

use crate::app_model::AppModel;
use crate::needs_you::settled;
use crate::session::HeaderNoticeKind;
use crate::text_input::{NativeTextInput, Submit};
use lines::{FileDiff, Line, Row, Side, Target};

pub(crate) struct NoteDraft {
    pub(crate) target: Target,
    /// The note being rewritten; `None` for a new one.
    pub(crate) note: Option<String>,
    pub(crate) input: Entity<NativeTextInput>,
    _submit: Subscription,
}

/// A note on its way to the host.
struct NoteWrite {
    checkpoint: String,
    note: Option<String>,
    target: Target,
    excerpt: String,
    text: String,
}

impl NoteWrite {
    fn apply(self, persistence: &PersistenceService) -> Result<(), PersistenceServiceError> {
        // A note the host does not know yet was written on this page a moment ago.
        let known = match &self.note {
            Some(id) if id.starts_with("new-") => persistence
                .checkpoint_notes(&self.checkpoint)?
                .into_iter()
                .rev()
                .find(|note| {
                    !note.sent
                        && note.path == self.target.path
                        && (note.line_start, note.line_end) == (self.target.start, self.target.end)
                })
                .map(|note| note.id),
            id => id.clone(),
        };
        match known {
            Some(id) => persistence.edit_checkpoint_note(&id, &self.text),
            None => persistence
                .add_checkpoint_note(
                    &self.checkpoint,
                    &self.target.path,
                    self.target.start,
                    self.target.end,
                    &self.excerpt,
                    &self.text,
                )
                .map(|_| ()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReviewAsk {
    Stop,
    /// Approve with notes the agent never got.
    ApproveWithNotes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TakeFocus {
    Page,
    Safe,
    Draft,
    Result,
    Back,
}

pub(crate) struct CheckpointReview {
    pub(crate) item: NeedsYouItem,
    pub(crate) files: Vec<FileDiff>,
    pub(crate) loading: bool,
    pub(crate) load_error: Option<SharedString>,
    pub(crate) selected: usize,
    /// The path asked for before the files arrived.
    wanted: Option<String>,
    pub(crate) rows: Vec<Row>,
    pub(crate) list: ListState,
    /// The line the keyboard is on, as an index of the rows, and where a range began.
    pub(crate) cursor: Option<usize>,
    pub(crate) range: Option<usize>,
    pub(crate) notes: Vec<CheckpointNoteView>,
    pub(crate) draft: Option<NoteDraft>,
    pub(crate) general: Entity<NativeTextInput>,
    /// The result of the agent being edited.
    pub(crate) result: Option<Entity<NativeTextInput>>,
    pub(crate) output: String,
    /// A file held back for its size is being read.
    pub(crate) opening: bool,
    pub(crate) asking: Option<ReviewAsk>,
    pub(crate) sending: bool,
    pub(crate) error: Option<SharedString>,
    /// It was answered while the page was open: it can be read, not answered.
    pub(crate) closed: Option<SharedString>,
    pub(crate) focus: FocusHandle,
    pub(crate) safe_focus: FocusHandle,
    take_focus: Option<TakeFocus>,
    /// Frames in which the note being written is brought into sight: its height is only known
    /// once it was drawn.
    reveal_draft: u8,
    return_focus: Option<FocusHandle>,
    pub(crate) files_scroll: gpui::ScrollHandle,
    /// When the page came up: until it is opaque, the screen under it is seen.
    opened: Instant,
    tasks: Vec<Task<()>>,
    /// Resolves when the last change of the notes reached the host.
    note_writes: Option<tokio::sync::oneshot::Receiver<()>>,
    _general: [Subscription; 2],
}

/// What a reading of the core brings to the page.
pub(crate) struct Loaded {
    pub(crate) files: Vec<FileDiff>,
    pub(crate) notes: Vec<CheckpointNoteView>,
    pub(crate) output: String,
}

impl CheckpointReview {
    fn new(item: NeedsYouItem, cx: &mut Context<AppModel>) -> Self {
        let general = cx.new(|cx| {
            NativeTextInput::new("A general note", cx)
                .multiline()
                .compact()
                .max_rows(3)
        });
        // Enter in the general note asks for the adjustment, as in the quick card.
        let subscription = cx.subscribe(&general, |model, _, _: &Submit, cx| {
            model.send_review_notes(cx);
        });
        let redraw = cx.observe(&general, |_, _, cx| cx.notify());
        Self {
            item,
            files: Vec::new(),
            loading: true,
            load_error: None,
            selected: 0,
            wanted: None,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(200.0)),
            cursor: None,
            range: None,
            notes: Vec::new(),
            draft: None,
            general,
            result: None,
            output: String::new(),
            opening: false,
            asking: None,
            sending: false,
            error: None,
            closed: None,
            focus: cx.focus_handle(),
            safe_focus: cx.focus_handle(),
            take_focus: Some(TakeFocus::Page),
            reveal_draft: 0,
            return_focus: None,
            files_scroll: gpui::ScrollHandle::new(),
            opened: Instant::now(),
            tasks: Vec::new(),
            note_writes: None,
            _general: [subscription, redraw],
        }
    }

    /// Nothing of the screen under the page can be seen any more.
    pub(crate) fn hides_the_screen(&self) -> bool {
        crate::motion::reduced_motion() || self.opened.elapsed() > page::ARRIVES * 2
    }

    pub(crate) fn file(&self) -> Option<&FileDiff> {
        self.files.get(self.selected)
    }

    /// The developer is writing something the agent would not get if they approved now.
    fn is_writing(&self, cx: &gpui::App) -> bool {
        let filled = |input: &Entity<NativeTextInput>| !input.read(cx).value().trim().is_empty();
        filled(&self.general)
            || self
                .draft
                .as_ref()
                .is_some_and(|draft| filled(&draft.input))
    }

    pub(crate) fn unsent(&self) -> usize {
        self.notes.iter().filter(|note| !note.sent).count()
    }

    pub(crate) fn notes_in(&self, path: &str) -> usize {
        self.notes
            .iter()
            .filter(|note| !note.sent && note.path == path)
            .count()
    }

    pub(crate) fn can_answer(&self) -> bool {
        !self.sending && self.closed.is_none()
    }

    pub(crate) fn take_loaded(&mut self, loaded: Loaded) {
        self.loading = false;
        self.files = loaded.files;
        self.notes = loaded.notes;
        self.output = loaded.output;
        self.selected = self
            .wanted
            .take()
            .and_then(|path| self.files.iter().position(|file| file.path == path))
            .unwrap_or(0);
        self.show_rows(false);
    }

    /// Draws the file again. `stay` keeps the lines on screen where they are.
    fn show_rows(&mut self, stay: bool) {
        let rows = match self.file() {
            Some(file) => lines::rows(
                file,
                &self.notes,
                self.draft.as_ref().and_then(|draft| draft.note.as_deref()),
                self.draft.as_ref().map(|draft| &draft.target),
            ),
            None => Vec::new(),
        };
        let top = self.list.logical_scroll_top();
        // The line at the top stays the same line, whatever was put above it.
        let held = self
            .rows
            .get(top.item_ix)
            .and_then(|held| rows.iter().position(|row| row == held));
        let cursor = self.cursor.and_then(|at| self.rows.get(at)).cloned();
        self.list.reset(rows.len());
        if stay {
            self.list.scroll_to(ListOffset {
                item_ix: held
                    .unwrap_or(top.item_ix)
                    .min(rows.len().saturating_sub(1)),
                offset_in_item: top.offset_in_item,
            });
            self.cursor = cursor.and_then(|line| rows.iter().position(|row| *row == line));
        } else {
            self.cursor = None;
        }
        self.range = None;
        self.rows = rows;
    }

    /// The numbers of the lines the cursor holds, for a note.
    fn target(&self) -> Option<Target> {
        let file = self.file()?;
        let at = self.cursor?;
        let from = self.range.unwrap_or(at);
        let numbers: Vec<u32> = self.rows[from.min(at)..=from.max(at)]
            .iter()
            .filter_map(|row| match row {
                Row::Line(index) => match &file.lines()[*index] {
                    Line::Code { side, number, .. } if *side != Side::Removed => Some(*number),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        Some(Target {
            path: file.path.clone(),
            start: *numbers.iter().min()?,
            end: *numbers.iter().max()?,
        })
    }

    /// Moves the line the keyboard is on, past notes, gaps and removed lines.
    fn step(&mut self, forward: bool, extend: bool) {
        let Some(file) = self.files.get(self.selected) else {
            return;
        };
        let readable = |row: &Row| {
            matches!(row, Row::Line(index)
                if matches!(&file.lines()[*index], Line::Code { side, .. } if *side != Side::Removed))
        };
        let start = self
            .cursor
            .unwrap_or_else(|| self.list.logical_scroll_top().item_ix.saturating_sub(1));
        let next = if forward {
            let from = if self.cursor.is_some() {
                start + 1
            } else {
                start
            };
            (from..self.rows.len()).find(|at| readable(&self.rows[*at]))
        } else {
            (0..start).rev().find(|at| readable(&self.rows[*at]))
        };
        let Some(next) = next else {
            return;
        };
        if extend {
            self.range.get_or_insert(self.cursor.unwrap_or(next));
        } else {
            self.range = None;
        }
        self.cursor = Some(next);
        self.list.scroll_to_reveal_item(next);
    }

    pub(crate) fn holds(&self, at: usize) -> bool {
        match (self.cursor, self.range) {
            (Some(cursor), Some(from)) => (from.min(cursor)..=from.max(cursor)).contains(&at),
            (Some(cursor), None) => cursor == at,
            _ => false,
        }
    }
}

impl AppModel {
    /// Opens the page over the screen (`N163`).
    pub(crate) fn open_need_review(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(item) = self.needs_you.item(id).cloned() else {
            return;
        };
        if item.checkpoint().is_none() {
            return;
        }
        let back = self.needs_you.take_return_focus();
        self.close_needs_you(cx);
        // Another review may be open: what was written on it is kept, and the keyboard goes back
        // to where it was before the first one.
        let back = self
            .put_review_away(cx)
            .and_then(|review| review.return_focus)
            .or(back);
        if let Some(run) = &item.run {
            self.mark_seen_on_home(&run.execution_id);
        }
        let mut review = CheckpointReview::new(item, cx);
        review.return_focus = back;
        if let Some(text) = self.needs_you.kept(id, "general") {
            review
                .general
                .update(cx, |input, cx| input.set_value(text, cx));
        }
        self.checkpoint_review = Some(review);
        self.load_checkpoint_review(cx);
        cx.notify();
    }

    fn load_checkpoint_review(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        let id = review.item.id.clone();
        let Some(core) = self.core.clone() else {
            #[cfg(any(test, feature = "visual-qa"))]
            {
                let loaded = crate::needs_you::demo::review(&review.item);
                review.take_loaded(loaded);
            }
            return;
        };
        let (project, checkpoint, execution) = {
            let Some(checkpoint) = review.item.checkpoint() else {
                return;
            };
            (
                review.item.project_id.clone(),
                checkpoint.id.clone(),
                checkpoint.execution_id.clone(),
            )
        };
        let runtime = core.runtime_handle().clone();
        let task = cx.spawn(async move |this, cx| {
            let read = runtime
                .spawn_blocking(move || {
                    let persistence = core.persistence();
                    let mut files: Vec<FileDiff> = persistence
                        .execution_changes(&project, &execution)?
                        .into_iter()
                        .map(FileDiff::new)
                        .collect();
                    files.sort_by(|a, b| a.path.cmp(&b.path));
                    Ok::<_, ikore_core::persistence_service::PersistenceServiceError>(Loaded {
                        files,
                        notes: persistence.checkpoint_notes(&checkpoint)?,
                        output: persistence.pipeline_checkpoint_output(&checkpoint)?,
                    })
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|read| read.map_err(|error| error.to_string()));
            let _ = this.update(cx, |model, cx| {
                let Some(review) = model.review_of(&id) else {
                    return;
                };
                match read {
                    Ok(loaded) => review.take_loaded(loaded),
                    Err(error) => {
                        review.loading = false;
                        review.load_error = Some(error.into());
                    }
                }
                cx.notify();
            });
        });
        review.tasks.push(task);
    }

    pub(crate) fn retry_checkpoint_review(&mut self, cx: &mut Context<Self>) {
        if let Some(review) = self.checkpoint_review.as_mut() {
            review.loading = true;
            review.load_error = None;
        }
        self.load_checkpoint_review(cx);
        cx.notify();
    }

    fn review_of(&mut self, id: &str) -> Option<&mut CheckpointReview> {
        self.checkpoint_review
            .as_mut()
            .filter(|review| review.item.id == id)
    }

    /// The page takes what the list brings: the presentation of the Visualizer when it arrives,
    /// and the news that someone else answered (`N117`).
    pub(crate) fn review_follows_the_list(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        match self.needs_you.item(&review.item.id) {
            Some(item) => {
                if *item != review.item || review.closed.is_some() {
                    review.item = item.clone();
                    // It only looked answered: it waits again.
                    review.closed = None;
                    cx.notify();
                }
            }
            None if review.closed.is_none() && !review.sending => {
                review.closed = Some(
                    format!(
                        "Answered somewhere else at {}",
                        crate::time::current_clock_hhmm()
                    )
                    .into(),
                );
                review.asking = None;
                review.draft = None;
                review.result = None;
                review.show_rows(true);
                review.take_focus = Some(TakeFocus::Page);
                cx.notify();
            }
            None => {}
        }
    }

    /// Takes the page out with everything written on it kept for the next time.
    fn put_review_away(&mut self, cx: &mut Context<Self>) -> Option<CheckpointReview> {
        self.keep_open_note(cx);
        let review = self.checkpoint_review.take()?;
        if self.needs_you.item(&review.item.id).is_some() {
            let id = &review.item.id;
            let general = review.general.read(cx).value().to_owned();
            self.needs_you.keep(id, "general", general);
            if let Some(result) = &review.result {
                let text = result.read(cx).value().to_owned();
                self.needs_you.keep(id, "result", text);
            }
        }
        Some(review)
    }

    /// Takes the page away. What is under it never moved.
    pub(crate) fn close_checkpoint_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut review) = self.put_review_away(cx) {
            let back = review
                .return_focus
                .take()
                .unwrap_or_else(|| self.shell_focus.clone());
            back.focus(window);
            cx.notify();
        }
    }

    /// The developer goes to another screen: the page does not follow.
    pub(crate) fn leave_checkpoint_review(&mut self, cx: &mut Context<Self>) {
        if self.put_review_away(cx).is_some() {
            cx.notify();
        }
    }

    /// One step back: a note, an edit or a question first, then the page.
    pub(crate) fn review_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        if review.asking.take().is_some() {
            review.take_focus = Some(TakeFocus::Page);
        } else if let Some(result) = review.result.take() {
            // The text comes back when "Edit and approve" opens again.
            review.take_focus = Some(TakeFocus::Page);
            let (id, text) = (review.item.id.clone(), result.read(cx).value().to_owned());
            self.needs_you.keep(&id, "result", text);
        } else if review.draft.take().is_some() {
            review.show_rows(true);
            review.take_focus = Some(TakeFocus::Page);
        } else if review.cursor.take().is_some() {
            review.range = None;
        } else {
            self.close_checkpoint_review(window, cx);
            return;
        }
        cx.notify();
    }

    pub(crate) fn select_review_file(&mut self, index: usize, cx: &mut Context<Self>) {
        self.keep_open_note(cx);
        if let Some(review) = self.checkpoint_review.as_mut()
            && index < review.files.len()
            && index != review.selected
        {
            review.selected = index;
            review.draft = None;
            review.files_scroll.scroll_to_item(index);
            review.show_rows(false);
            cx.notify();
        }
    }

    pub(crate) fn select_review_path(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        match review.files.iter().position(|file| file.path == path) {
            Some(index) => self.select_review_file(index, cx),
            None => review.wanted = Some(path.to_owned()),
        }
    }

    /// Goes to a line a note of the presentation is about.
    pub(crate) fn show_review_line(
        &mut self,
        path: &str,
        line: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        self.select_review_path(path, cx);
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        let Some(line) = line else {
            return;
        };
        let at = review.file().and_then(|file| {
            review.rows.iter().position(|row| {
                matches!(row, Row::Line(index)
                    if matches!(&file.lines()[*index], Line::Code { side, number, .. }
                        if *side != Side::Removed && *number >= line))
            })
        });
        if let Some(at) = at {
            review.cursor = Some(at);
            review.range = None;
            review.list.scroll_to_reveal_item(at);
        }
        cx.notify();
    }

    /// Reads a file that was held back for its size (`OV11`), off the interface thread.
    pub(crate) fn open_guarded_file(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        let Some(mut file) = review.file().cloned() else {
            return;
        };
        let id = review.item.id.clone();
        review.opening = true;
        let task = cx.spawn(async move |this, cx| {
            let file = cx
                .background_executor()
                .spawn(async move {
                    file.open();
                    file
                })
                .await;
            let _ = this.update(cx, |model, cx| {
                let Some(review) = model.review_of(&id) else {
                    return;
                };
                review.opening = false;
                let shown = review.file().is_some_and(|known| known.path == file.path);
                if let Some(place) = review
                    .files
                    .iter_mut()
                    .find(|known| known.path == file.path)
                {
                    *place = file;
                }
                // The developer may be reading another file by now.
                if shown {
                    review.show_rows(false);
                }
                cx.notify();
            });
        });
        review.tasks.push(task);
        cx.notify();
    }

    pub(crate) fn step_review_line(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        if let Some(review) = self.checkpoint_review.as_mut() {
            review.step(forward, extend);
            cx.notify();
        }
    }

    pub(crate) fn step_review_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(review) = &self.checkpoint_review else {
            return;
        };
        let next = if forward {
            review.selected + 1
        } else {
            review.selected.wrapping_sub(1)
        };
        self.select_review_file(next, cx);
    }

    /// Starts a note on the line of the row, or on the range up to it.
    pub(crate) fn note_on_row(&mut self, at: usize, extend: bool, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        if extend && review.cursor.is_some() {
            let from = review.range.or(review.cursor);
            review.range = from;
        } else {
            review.range = None;
        }
        review.cursor = Some(at);
        self.note_on_line(cx);
    }

    /// Starts a note where the keyboard is (`N121`). The key is a plain letter: no `Ctrl+Alt`,
    /// which is `AltGr` on many keyboards.
    pub(crate) fn note_on_line(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        if !review.can_answer() {
            return;
        }
        let Some(target) = review.target() else {
            return;
        };
        // A line that has a note not sent yet opens it, instead of a second one.
        let existing = review
            .notes
            .iter()
            .find(|note| {
                !note.sent
                    && note.path == target.path
                    && note.line_start == target.start
                    && note.line_end == target.end
            })
            .map(|note| note.id.clone());
        match existing {
            Some(id) => self.edit_review_note(&id, cx),
            None => self.write_review_note(target, None, String::new(), cx),
        }
    }

    pub(crate) fn edit_review_note(&mut self, note: &str, cx: &mut Context<Self>) {
        let Some(review) = &self.checkpoint_review else {
            return;
        };
        if !review.can_answer() {
            return;
        }
        let Some(note) = review.notes.iter().find(|known| known.id == note).cloned() else {
            return;
        };
        let target = Target {
            path: note.path,
            start: note.line_start,
            end: note.line_end,
        };
        self.write_review_note(target, Some(note.id), note.comment, cx);
    }

    fn write_review_note(
        &mut self,
        target: Target,
        note: Option<String>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.keep_open_note(cx);
        let input = cx.new(|cx| {
            let mut input = NativeTextInput::new("What should change here?", cx)
                .multiline()
                .compact()
                .max_rows(5);
            input.set_value(text, cx);
            input
        });
        let submit = cx.subscribe(&input, |model, _, _: &Submit, cx| {
            model.save_review_note(cx);
        });
        if let Some(review) = self.checkpoint_review.as_mut() {
            review.draft = Some(NoteDraft {
                target,
                note,
                input,
                _submit: submit,
            });
            review.show_rows(true);
            review.take_focus = Some(TakeFocus::Draft);
            review.reveal_draft = 2;
        }
        cx.notify();
    }

    /// The note being written, ready to be kept. `None` when nothing was written.
    fn written_note(&self, cx: &gpui::App) -> Option<NoteWrite> {
        let review = self.checkpoint_review.as_ref()?;
        let draft = review.draft.as_ref()?;
        let text = draft.input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return None;
        }
        let excerpt = review
            .files
            .iter()
            .find(|file| file.path == draft.target.path)
            .map(|file| lines::excerpt(file, &draft.target))
            .unwrap_or_default();
        Some(NoteWrite {
            checkpoint: review.item.checkpoint()?.id.clone(),
            note: draft.note.clone(),
            target: draft.target.clone(),
            excerpt,
            text,
        })
    }

    /// Going to another line, file or page keeps the note that was open.
    fn keep_open_note(&mut self, cx: &mut Context<Self>) {
        let changed = self.checkpoint_review.as_ref().is_some_and(|review| {
            review.can_answer()
                && review.draft.as_ref().is_some_and(|draft| {
                    let before = draft
                        .note
                        .as_ref()
                        .and_then(|id| review.notes.iter().find(|note| note.id == *id))
                        .map(|note| note.comment.as_str());
                    before != Some(draft.input.read(cx).value().trim())
                })
        });
        if changed {
            self.save_review_note(cx);
        }
        if let Some(review) = self.checkpoint_review.as_mut()
            && review.draft.take().is_some()
        {
            review.show_rows(true);
        }
    }

    /// Keeps the note, off the interface thread. It is on the page at once; if the host refuses
    /// it, the page says why and reads the notes again. An unsent note left empty is taken back.
    pub(crate) fn save_review_note(&mut self, cx: &mut Context<Self>) {
        let Some(write) = self.written_note(cx) else {
            let emptied = self.checkpoint_review.as_ref().and_then(|review| {
                let id = review.draft.as_ref()?.note.clone()?;
                review
                    .notes
                    .iter()
                    .any(|note| note.id == id && !note.sent)
                    .then_some(id)
            });
            if let Some(id) = emptied {
                if let Some(review) = self.checkpoint_review.as_mut() {
                    review.draft = None;
                    review.take_focus = Some(TakeFocus::Page);
                }
                self.remove_review_note(&id, cx);
            }
            return;
        };
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        match write
            .note
            .as_ref()
            .and_then(|id| review.notes.iter_mut().find(|known| known.id == *id))
        {
            Some(known) => {
                known.comment = write.text.clone();
                known.sent = false;
                known.batch_id = None;
            }
            None => review.notes.push(CheckpointNoteView {
                // The host gives it its own id at the next reading.
                id: format!("new-{}", uuid::Uuid::new_v4()),
                agent_version: String::new(),
                path: write.target.path.clone(),
                line_start: write.target.start,
                line_end: write.target.end,
                excerpt: write.excerpt.clone(),
                comment: write.text.clone(),
                sent: false,
                batch_id: None,
            }),
        }
        review.draft = None;
        review.error = None;
        review.show_rows(true);
        review.take_focus = Some(TakeFocus::Page);
        self.change_notes(move |persistence| write.apply(persistence), cx);
        cx.notify();
    }

    pub(crate) fn remove_review_note(&mut self, note: &str, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        review.notes.retain(|known| known.id != note);
        review.show_rows(true);
        let note = note.to_owned();
        self.change_notes(
            move |persistence| persistence.remove_checkpoint_note(&note),
            cx,
        );
        cx.notify();
    }

    /// One change of the notes at a time, in the order they were made, then what the host has.
    fn change_notes(
        &mut self,
        change: impl FnOnce(&PersistenceService) -> Result<(), PersistenceServiceError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let (Some(core), Some(review)) = (self.core.clone(), self.checkpoint_review.as_mut())
        else {
            return;
        };
        let Some(checkpoint) = review.item.checkpoint().map(|found| found.id.clone()) else {
            return;
        };
        let id = review.item.id.clone();
        let runtime = core.runtime_handle().clone();
        let before = review.note_writes.take();
        let (done, after) = tokio::sync::oneshot::channel::<()>();
        review.note_writes = Some(after);
        // Detached: closing the page does not take back a note already written.
        cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                let _ = before.await;
            }
            let read = runtime
                .spawn_blocking(move || {
                    let persistence = core.persistence();
                    let changed = change(persistence).map_err(|error| error.to_string());
                    let notes = persistence
                        .checkpoint_notes(&checkpoint)
                        .map_err(|error| error.to_string());
                    (changed, notes)
                })
                .await;
            let _ = done.send(());
            let _ = this.update(cx, |model, cx| {
                let Some(review) = model.review_of(&id) else {
                    return;
                };
                if let Ok((changed, notes)) = read {
                    if let Err(error) = changed {
                        review.error = Some(error.into());
                    }
                    // What is being written now names a note by the id it has on the page.
                    if let Ok(notes) = notes
                        && review.draft.is_none()
                    {
                        review.notes = notes;
                        review.show_rows(true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn ask_in_review(&mut self, ask: ReviewAsk, cx: &mut Context<Self>) {
        if let Some(review) = self.checkpoint_review.as_mut()
            && review.can_answer()
        {
            review.asking = Some(ask);
            review.take_focus = Some(TakeFocus::Safe);
            cx.notify();
        }
    }

    pub(crate) fn edit_review_result(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        let text = self
            .needs_you
            .kept(&review.item.id, "result")
            .unwrap_or_else(|| review.output.clone());
        let input = cx.new(|cx| {
            let mut input = NativeTextInput::new("The result that goes on", cx)
                .multiline()
                .enter_inserts_newline()
                .fills();
            input.set_value(text, cx);
            input
        });
        review.result = Some(input);
        review.asking = None;
        review.take_focus = Some(TakeFocus::Result);
        cx.notify();
    }

    /// Approve, from the button. Notes nobody received are worth a question first.
    pub(crate) fn approve_review(&mut self, cx: &mut Context<Self>) {
        let unsent = self
            .checkpoint_review
            .as_ref()
            .is_some_and(|review| review.unsent() > 0 || review.is_writing(cx));
        if unsent {
            self.ask_in_review(ReviewAsk::ApproveWithNotes, cx);
        } else {
            self.decide_review(CheckpointDecision::Approve, cx);
        }
    }

    /// Every note not sent yet, and the general one, in one batch (`N121`).
    pub(crate) fn send_review_notes(&mut self, cx: &mut Context<Self>) {
        let Some(review) = &self.checkpoint_review else {
            return;
        };
        let note = review.general.read(cx).value().trim().to_owned();
        if !review.is_writing(cx) && review.unsent() == 0 {
            return;
        }
        // A note still open goes with the others.
        self.decide_review(CheckpointDecision::RequestAdjustment { note }, cx);
    }

    pub(crate) fn approve_edited_result(&mut self, cx: &mut Context<Self>) {
        let Some(output) = self
            .checkpoint_review
            .as_ref()
            .and_then(|review| review.result.as_ref())
            .map(|input| input.read(cx).value().to_owned())
            .filter(|text| !text.trim().is_empty())
        else {
            return;
        };
        self.decide_review(CheckpointDecision::EditAndApprove { output }, cx);
    }

    pub(crate) fn decide_review(&mut self, decision: CheckpointDecision, cx: &mut Context<Self>) {
        if matches!(decision, CheckpointDecision::RequestAdjustment { .. }) {
            self.keep_open_note(cx);
        }
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        if !review.can_answer() {
            return;
        }
        let id = review.item.id.clone();
        let what = match &decision {
            CheckpointDecision::Approve => "Approved",
            CheckpointDecision::RequestAdjustment { .. } => "Adjustment requested",
            CheckpointDecision::EditAndApprove { .. } => "Approved with your edit",
            CheckpointDecision::Stop => "Stopped",
            CheckpointDecision::Answer { .. } => "Answered",
        };
        let text = format!(
            "{what} · {} · {}",
            review.item.project_name,
            crate::needs_you::words::place(&review.item)
        );
        review.asking = None;
        review.error = None;
        let Some(core) = self.core.clone() else {
            self.finish_review(&id, text, cx);
            return;
        };
        let Some(checkpoint) = review.item.checkpoint().map(|found| found.id.clone()) else {
            return;
        };
        review.sending = true;
        let runtime = core.runtime_handle().clone();
        let notes = review.note_writes.take();
        let task = cx.spawn(async move |this, cx| {
            // The batch takes every note, also the one written a moment ago.
            if let Some(notes) = notes {
                let _ = notes.await;
            }
            let result = runtime
                .spawn_blocking(move || {
                    core.persistence()
                        .resolve_pipeline_checkpoint(
                            &checkpoint,
                            decision,
                            &uuid::Uuid::new_v4().to_string(),
                        )
                        .map_err(|error| error.to_string())
                        .and_then(settled)
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            let _ = this.update(cx, |model, cx| {
                match result {
                    Ok(()) => model.finish_review(&id, text, cx),
                    Err(reason) => {
                        if let Some(review) = model.review_of(&id) {
                            review.sending = false;
                            review.error = Some(reason.into());
                        }
                    }
                }
                model.refresh_needs_you(cx);
                model.refresh_projects_sidebar(cx);
                cx.notify();
            });
        });
        review.tasks.push(task);
        cx.notify();
    }

    fn finish_review(&mut self, id: &str, receipt: String, cx: &mut Context<Self>) {
        let project = self
            .review_of(id)
            .map(|review| review.item.project_id.clone())
            .unwrap_or_default();
        self.needs_you.drop_answered(id);
        self.note_resolved(&project, receipt.clone());
        self.derive_home();
        self.note_need_answered(id, cx);
        if let Some(review) = self.review_of(id) {
            // The window is not at hand here: the next frame takes the page away.
            review.take_focus = Some(TakeFocus::Back);
        }
        self.push_header_notice(HeaderNoticeKind::Notice, receipt, cx);
        cx.notify();
    }

    /// Gives the keyboard to what asked for it. Called on every frame the page is up.
    fn settle_review_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        if review.reveal_draft > 0 {
            review.reveal_draft -= 1;
            if let Some(at) = review.rows.iter().position(|row| *row == Row::Draft) {
                review.list.scroll_to_reveal_item(at);
            }
            window.request_animation_frame();
        }
        let Some(wanted) = review.take_focus.take() else {
            return;
        };
        if review.return_focus.is_none() && !review.focus.contains_focused(window, cx) {
            review.return_focus = window.focused(cx);
        }
        match wanted {
            TakeFocus::Page => review.focus.focus(window),
            TakeFocus::Safe => review.safe_focus.focus(window),
            TakeFocus::Draft => {
                if let Some(draft) = &review.draft {
                    draft.input.read(cx).focus_handle(cx).focus(window);
                }
            }
            TakeFocus::Result => {
                if let Some(result) = &review.result {
                    result.read(cx).focus_handle(cx).focus(window);
                }
            }
            TakeFocus::Back => self.close_checkpoint_review(window, cx),
        }
    }
}

/// The notes the agent got on earlier versions, whose lines are not in this diff any more.
pub(crate) fn earlier_notes(review: &CheckpointReview) -> Vec<&CheckpointNoteView> {
    let placed: HashSet<&str> = review
        .notes
        .iter()
        .filter(|note| {
            review
                .files
                .iter()
                .any(|file| lines::line_of_note(file, note).is_some())
        })
        .map(|note| note.id.as_str())
        .collect();
    review
        .notes
        .iter()
        .filter(|note| note.sent && !placed.contains(note.id.as_str()))
        .collect()
}

/// The change is worth reading as a diff; otherwise the agent's own words are the result.
pub(crate) fn has_diff(review: &CheckpointReview) -> bool {
    !review.files.is_empty()
        || matches!(&review.item.need, Need::Review { size, .. } if !size.files.is_empty())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
