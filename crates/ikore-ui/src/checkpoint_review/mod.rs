//! The review of a checkpoint on a page of its own (`N48`, `N121`, `N122`, `N163`): the diff of
//! the run with who wrote each line, the notes by line, and the four answers.
//!
//! The page lies over the screen; nothing under it changes. A checkpoint of another project is a
//! visit: `Esc` takes the page away, and the developer is exactly where they were, with the same
//! zoom, selection and scroll.

pub(crate) mod lines;
pub(crate) mod page;
pub(crate) mod visit;

use std::collections::HashSet;

use gpui::{
    Context, Entity, FocusHandle, Focusable, ListAlignment, ListOffset, ListState, SharedString,
    Subscription, Task, Window, prelude::*, px,
};
use ikore_core::persistence_service::{CheckpointDecision, CheckpointNoteView, Need, NeedsYouItem};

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
    tasks: Vec<Task<()>>,
    _general: Subscription,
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
        let subscription = cx.observe(&general, |_, _, cx| cx.notify());
        Self {
            item,
            files: Vec::new(),
            loading: true,
            load_error: None,
            selected: 0,
            wanted: None,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(600.0)),
            cursor: None,
            range: None,
            notes: Vec::new(),
            draft: None,
            general,
            result: None,
            output: String::new(),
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
            tasks: Vec::new(),
            _general: subscription,
        }
    }

    pub(crate) fn file(&self) -> Option<&FileDiff> {
        self.files.get(self.selected)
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
        let mut review = CheckpointReview::new(item, cx);
        review.return_focus = back;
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
            let loaded = crate::needs_you::demo::review(&review.item);
            review.take_loaded(loaded);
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
            Some(item) if *item != review.item => {
                review.item = item.clone();
                cx.notify();
            }
            Some(_) => {}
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

    /// Takes the page away. What is under it never moved.
    pub(crate) fn close_checkpoint_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut review) = self.checkpoint_review.take() {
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
        if self.checkpoint_review.take().is_some() {
            cx.notify();
        }
    }

    /// One step back: a note, an edit or a question first, then the page.
    pub(crate) fn review_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        if review.asking.take().is_some() || review.result.take().is_some() {
            review.take_focus = Some(TakeFocus::Page);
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
        review.loading = true;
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
                review.loading = false;
                if let Some(place) = review
                    .files
                    .iter_mut()
                    .find(|known| known.path == file.path)
                {
                    *place = file;
                }
                review.show_rows(false);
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

    pub(crate) fn save_review_note(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        let Some(draft) = &review.draft else {
            return;
        };
        let text = draft.input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let (target, note) = (draft.target.clone(), draft.note.clone());
        let excerpt = review
            .file()
            .map(|file| lines::excerpt(file, &target))
            .unwrap_or_default();
        let Some(checkpoint) = review.item.checkpoint() else {
            return;
        };
        let checkpoint_id = checkpoint.id.clone();
        let saved = match &self.core {
            None => {
                // The demonstration keeps its notes on the page.
                let id = note
                    .clone()
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                match review.notes.iter_mut().find(|known| known.id == id) {
                    Some(known) => {
                        known.comment = text;
                        known.sent = false;
                        known.batch_id = None;
                    }
                    None => review.notes.push(CheckpointNoteView {
                        id,
                        agent_version: String::new(),
                        path: target.path,
                        line_start: target.start,
                        line_end: target.end,
                        excerpt,
                        comment: text,
                        sent: false,
                        batch_id: None,
                    }),
                }
                Ok(())
            }
            Some(core) => {
                let persistence = core.persistence();
                match &note {
                    Some(note) => persistence.edit_checkpoint_note(note, &text),
                    None => persistence
                        .add_checkpoint_note(
                            &checkpoint_id,
                            &target.path,
                            target.start,
                            target.end,
                            &excerpt,
                            &text,
                        )
                        .map(|_| ()),
                }
                .and_then(|()| persistence.checkpoint_notes(&checkpoint_id))
                .map(|notes| review.notes = notes)
                .map_err(|error| error.to_string())
            }
        };
        match saved {
            Ok(()) => {
                review.draft = None;
                review.error = None;
                review.show_rows(true);
                review.take_focus = Some(TakeFocus::Page);
            }
            Err(error) => review.error = Some(error.into()),
        }
        cx.notify();
    }

    pub(crate) fn remove_review_note(&mut self, note: &str, cx: &mut Context<Self>) {
        let Some(review) = self.checkpoint_review.as_mut() else {
            return;
        };
        let removed = match &self.core {
            None => Ok(()),
            Some(core) => core.persistence().remove_checkpoint_note(note),
        };
        match removed {
            Ok(()) => {
                review.notes.retain(|known| known.id != note);
                review.show_rows(true);
            }
            Err(error) => review.error = Some(error.to_string().into()),
        }
        cx.notify();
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
        let text = review.output.clone();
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
        let notes = self
            .checkpoint_review
            .as_ref()
            .map_or(0, |review| review.unsent());
        if notes > 0 {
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
        if note.is_empty() && review.unsent() == 0 {
            return;
        }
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
        let task = cx.spawn(async move |this, cx| {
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
        self.needs_you.drop_answered(id);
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
