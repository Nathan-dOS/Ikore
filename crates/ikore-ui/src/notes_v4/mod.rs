//! The Notes screen of the v4 design (`N244`, `N245`, `R116–R127`): a notebook of loose ideas.
//! The capture box is always ready, the wall shows the notes of every project by time, a note
//! grows into its page with the conversation with the Notes Scribe, and "Review new" goes through
//! the new ones one at a time.
//!
//! Loading follows the pattern of the other screens: the work runs on the blocking pool, a
//! generation guard drops stale results and one reading is applied on the interface thread. The
//! Scribe answers later; its `AppEvent::Notes` triggers the reading that shows the result.

mod card;
mod page;
mod panel;
mod review;
mod view;
pub(crate) mod wall;

#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod demo;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod shots;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Bounds, Context, Entity, ListAlignment, ListState, Pixels, Subscription, Window, px,
};
use ikore_core::companion_notes::{
    CaptureNoteRequest, CompanionNote, CompanionNotesService, NoteSource, NoteStatus, NoteTag,
    NoteTurn, NotesSnapshot,
};

use crate::app_model::{AppModel, AppView};
use crate::session::HeaderNoticeKind;
use crate::text_input::{NativeTextInput, Submit};

pub(crate) use panel::panel;
pub(crate) use view::{
    crumbs, leave_to_wall, notes_screen, project_chip, search, status_segments, voice_segment,
};

/// A card grows into its page, the words of the note coming as it starts.
pub(crate) const OPENS: Duration = Duration::from_millis(460);
pub(crate) const WORDS_COME: Duration = Duration::from_millis(200);
/// The page folds back into its card, its words leaving first, and the card glows.
pub(crate) const CLOSES: Duration = Duration::from_millis(440);
pub(crate) const WORDS_LEAVE: Duration = Duration::from_millis(200);
pub(crate) const GHOST_FADES: Duration = Duration::from_millis(240);
pub(crate) const GLOWS: Duration = Duration::from_millis(1_200);
/// Cards coming in on arrival, and again when the project filter changes.
pub(crate) const ARRIVES: Duration = Duration::from_millis(280);
pub(crate) const ARRIVAL_STEP: Duration = Duration::from_millis(30);
pub(crate) const REFILTERS: Duration = Duration::from_millis(260);
pub(crate) const REFILTER_STEP: Duration = Duration::from_millis(25);
pub(crate) const STAGGERED: usize = 16;
/// A new note enters the wall.
pub(crate) const POPS: Duration = Duration::from_millis(300);
/// What an adjustment changed stays lit, then fades.
pub(crate) const HIGHLIGHT_HOLDS: Duration = Duration::from_millis(2_600);
pub(crate) const HIGHLIGHT_FADES: Duration = Duration::from_millis(1_400);
/// "Review new": the layer, the card that leaves and the one that comes.
pub(crate) const REVIEW_OPENS: Duration = Duration::from_millis(240);
pub(crate) const CARD_LEAVES: Duration = Duration::from_millis(220);
pub(crate) const CARD_COMES: Duration = Duration::from_millis(280);
/// The sections of a panel tab come in one after the other.
pub(crate) const TAB_COMES: Duration = Duration::from_millis(260);
pub(crate) const TAB_STEP: Duration = Duration::from_millis(30);
/// "Note saved · saved sound" in the status bar.
pub(crate) const SAVED_STAYS: Duration = Duration::from_millis(2_400);

/// The narrowest a card of the wall may be, and the space between two.
pub(crate) const CARD_MIN: f32 = 250.0;
pub(crate) const CARD_GAP: f32 = 10.0;
pub(crate) const WALL_PAD: f32 = 20.0;

/// The pipeline the Scribe is, as Pipelines and Logs know it (`N227`).
pub(crate) const NOTES_PIPELINE: &str = "builtin:notes";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelTab {
    Note,
    Scribe,
}

/// What the developer decided for a note under review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Keep,
    Pin,
    Archive,
    Delete,
    Feature,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    pub kept: usize,
    pub pinned: usize,
    pub archived: usize,
    pub features: usize,
    pub deleted: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct Review {
    /// The new notes when the review began: the ones that arrive later wait for the next one.
    pub ids: Vec<String>,
    pub at: usize,
    pub tally: Tally,
    /// Delete was asked once and waits for the confirmation.
    pub confirming: bool,
    pub opened: Instant,
    /// The card on its way out, and what it was decided to be.
    pub leaving: Option<(Verdict, Instant)>,
    pub entered: Instant,
}

impl Review {
    pub(crate) fn current(&self) -> Option<&str> {
        self.ids.get(self.at).map(String::as_str)
    }
}

/// A card growing into the page, or the page shrinking back into its card.
#[derive(Debug, Clone)]
pub(crate) struct Zoom {
    pub note: String,
    pub from: Bounds<Pixels>,
    pub since: Instant,
    pub back: bool,
}

/// What an adjustment changed, lit for a while.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Changed {
    pub note: String,
    pub title: bool,
    pub summary: bool,
    pub tags: bool,
    /// Lines of the content that are not in the version before.
    pub lines: Vec<usize>,
}

/// The voice note on its way into the wall, for the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Spoken {
    /// Captured: the Scribe is organizing it.
    Organizing(String),
    /// Ready, until the words leave.
    Saved(Instant),
}

pub(crate) struct NotesUi {
    /// The newest notes of every project.
    pub snapshot: NotesSnapshot,
    /// The Scribe's turns on the shown note, oldest first.
    pub history: Vec<NoteTurn>,
    pub history_of: Option<String>,
    /// The model the Scribe runs on the shown note's project.
    pub scribe_model: Option<String>,
    /// The note the panel is about.
    pub selected: Option<String>,
    /// The note whose page is over the wall.
    pub open: Option<String>,
    pub review: Option<Review>,
    /// The project the wall shows; `None` shows every one.
    pub filter: Option<String>,
    /// The project the next capture goes to; `None` follows the open one.
    pub capture_project: Option<String>,
    pub tag: Option<NoteTag>,
    pub source: Option<NoteSource>,
    pub archived_open: bool,
    pub panel_tab: PanelTab,
    pub tab_since: Option<Instant>,
    /// "Your words" of the page or of the review card.
    pub raw_open: bool,
    pub confirm_delete: Option<String>,
    pub failure_open: bool,
    pub capture: Entity<NativeTextInput>,
    pub search: Entity<NativeTextInput>,
    pub refine: Entity<NativeTextInput>,
    pub query: String,
    pub search_open: bool,
    pub search_pick: usize,
    _subscriptions: Vec<Subscription>,
    pub wall: ListState,
    pub rows: Rc<Vec<wall::Row>>,
    pub columns: usize,
    pub stage: Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// Where each card was drawn, for the card that grows from it.
    pub places: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    pub zoom: Option<Zoom>,
    pub arrived: Option<Instant>,
    pub refiltered: Option<Instant>,
    pub popped: HashMap<String, Instant>,
    pub glow: HashMap<String, Instant>,
    pub changed: Option<(Changed, Instant)>,
    pub spoken: Option<Spoken>,
    /// What waits for the project of a note to open: a way out of Notes.
    pub pending: Option<(String, Going)>,
    /// What the developer asked while another command was on its way.
    queued: VecDeque<Op>,
    /// The adjustment written and not sent, of each note.
    refine_drafts: HashMap<String, String>,
    refine_of: Option<String>,
    pub page_scroll: gpui::ScrollHandle,
    pub review_scroll: gpui::ScrollHandle,
    pub panel_scroll: gpui::ScrollHandle,
    pub busy: bool,
    reading: bool,
    read_again: bool,
    generation: u64,
    pub loaded: bool,
    pub error: Option<String>,
    /// The capture box takes the keyboard on the next frame: the screen was just entered.
    pub wants_focus: bool,
    /// The demonstration: every act stays in memory.
    pub demo: bool,
    #[cfg(any(test, feature = "visual-qa"))]
    pub demo_history: HashMap<String, Vec<NoteTurn>>,
    pub fixed_now: Option<chrono::DateTime<chrono::Utc>>,
}

impl NotesUi {
    pub(crate) fn new(cx: &mut Context<AppModel>) -> Self {
        let capture = cx.new(|cx| {
            NativeTextInput::new("A loose idea… the Notes Scribe organizes it later", cx)
                .bare()
                .multiline()
                .max_rows(7)
        });
        let search = cx.new(|cx| {
            NativeTextInput::new("Search notes", cx)
                .compact()
                .leading_inset(px(20.0))
        });
        let refine = cx.new(|cx| {
            NativeTextInput::new("Ask the Notes Scribe for a change…", cx)
                .composer()
                .max_rows(5)
        });
        let subscriptions = vec![
            cx.subscribe(&capture, |model, _, _: &Submit, cx| {
                model.notes_action(NotesAction::Capture, cx);
            }),
            cx.subscribe(&refine, |model, _, _: &Submit, cx| {
                model.notes_action(NotesAction::SendRefine, cx);
            }),
            cx.observe(&capture, |_, _, cx| cx.notify()),
            cx.observe(&search, |model, search, cx| {
                let written = search.read(cx).value().to_owned();
                if model.notes.query != written {
                    model.notes.search_open = !written.trim().is_empty();
                    model.notes.search_pick = 0;
                    model.notes.query = written;
                    cx.notify();
                }
            }),
            cx.observe(&refine, |_, _, cx| cx.notify()),
        ];
        Self {
            snapshot: NotesSnapshot::default(),
            history: Vec::new(),
            history_of: None,
            scribe_model: None,
            selected: None,
            open: None,
            review: None,
            filter: None,
            capture_project: None,
            tag: None,
            source: None,
            archived_open: false,
            panel_tab: PanelTab::Note,
            tab_since: None,
            raw_open: false,
            confirm_delete: None,
            failure_open: false,
            capture,
            search,
            refine,
            query: String::new(),
            search_open: false,
            search_pick: 0,
            _subscriptions: subscriptions,
            wall: ListState::new(0, ListAlignment::Top, px(400.0)),
            rows: Rc::default(),
            columns: 3,
            stage: Rc::default(),
            places: Rc::default(),
            zoom: None,
            arrived: None,
            refiltered: None,
            popped: HashMap::new(),
            glow: HashMap::new(),
            changed: None,
            spoken: None,
            pending: None,
            queued: VecDeque::new(),
            refine_drafts: HashMap::new(),
            refine_of: None,
            page_scroll: Default::default(),
            review_scroll: Default::default(),
            panel_scroll: Default::default(),
            busy: false,
            reading: false,
            read_again: false,
            generation: 0,
            loaded: false,
            error: None,
            wants_focus: false,
            demo: false,
            #[cfg(any(test, feature = "visual-qa"))]
            demo_history: HashMap::new(),
            fixed_now: None,
        }
    }

    pub(crate) fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.fixed_now.unwrap_or_else(chrono::Utc::now)
    }

    /// Whether the notes were read: before that, none is not what is known.
    pub(crate) fn known(&self) -> bool {
        self.loaded || (self.demo && self.error.is_none())
    }

    pub(crate) fn note(&self, id: &str) -> Option<&CompanionNote> {
        self.snapshot.notes.iter().find(|note| note.id == id)
    }

    /// The note the panel is about: the one under review, or the selected one.
    pub(crate) fn shown(&self) -> Option<&CompanionNote> {
        let id = match &self.review {
            Some(review) => review.current(),
            None => self.selected.as_deref(),
        };
        id.and_then(|id| self.note(id))
    }

    pub(crate) fn running_turn(&self, note: &str) -> Option<&String> {
        self.snapshot.running.get(note)
    }

    /// Whether the note is of the project the wall shows.
    pub(crate) fn in_scope(&self, note: &CompanionNote) -> bool {
        self.filter
            .as_deref()
            .is_none_or(|project| note.project_id == project)
    }

    /// The new notes of the shown projects, newest first: what "Review new" goes through.
    pub(crate) fn new_notes(&self) -> Vec<&CompanionNote> {
        self.snapshot
            .notes
            .iter()
            .filter(|note| note.is_new && !note.archived && self.in_scope(note))
            .collect()
    }

    /// The notes the wall shows: the scope, the tag and the source.
    pub(crate) fn listed(&self) -> impl Iterator<Item = &CompanionNote> {
        self.snapshot.notes.iter().filter(|note| {
            self.in_scope(note)
                && self.tag.is_none_or(|tag| note.tags.contains(&tag))
                && self.source.is_none_or(|source| note.source_type == source)
        })
    }

    pub(crate) fn filtering(&self) -> bool {
        self.tag.is_some() || self.source.is_some()
    }
}

/// Where a note sits on the wall, newest group first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Group {
    Pinned,
    Today,
    Yesterday,
    ThisWeek,
    Earlier,
    Archived,
}

impl Group {
    pub(crate) const ALL: [Self; 6] = [
        Self::Pinned,
        Self::Today,
        Self::Yesterday,
        Self::ThisWeek,
        Self::Earlier,
        Self::Archived,
    ];

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Pinned => "Pinned",
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::ThisWeek => "This week",
            Self::Earlier => "Earlier",
            Self::Archived => "Archived",
        }
    }

    pub(crate) fn of(note: &CompanionNote, now: chrono::DateTime<chrono::Utc>) -> Self {
        if note.archived {
            return Self::Archived;
        }
        if note.pinned {
            return Self::Pinned;
        }
        match days_ago(&note.created_at, now) {
            ..=0 => Self::Today,
            1 => Self::Yesterday,
            2..=6 => Self::ThisWeek,
            _ => Self::Earlier,
        }
    }
}

/// Whole days of the developer's calendar between the note and now.
pub(crate) fn days_ago(created: &str, now: chrono::DateTime<chrono::Utc>) -> i64 {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(created) else {
        return 0;
    };
    let local =
        |time: chrono::DateTime<chrono::Utc>| time.with_timezone(&chrono::Local).date_naive();
    (local(now) - local(at.with_timezone(&chrono::Utc))).num_days()
}

/// `10:12` today, `yesterday`, or the day of an older note.
pub(crate) fn when_words(created: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(created) else {
        return String::new();
    };
    let at = at.with_timezone(&chrono::Local);
    match days_ago(created, now) {
        ..=0 => at.format("%H:%M").to_string(),
        1 => "yesterday".into(),
        2..=6 => at.format("%a %-d").to_string(),
        _ => at.format("%-d %b").to_string(),
    }
}

/// The same with the time, for the page of a note.
pub(crate) fn when_long(created: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(created) else {
        return String::new();
    };
    let time = at.with_timezone(&chrono::Local).format("%H:%M");
    match days_ago(created, now) {
        ..=0 => format!("today {time}"),
        1 => format!("yesterday {time}"),
        _ => format!("{} {time}", when_words(created, now)),
    }
}

/// Words as they are read: the mark a removed secret leaves names its kind in one long word, which
/// ran out of a card. The one that is kept does not change.
pub(crate) fn readable(words: &str) -> String {
    const MARK: &str = "<REDACTED_SECRET";
    let mut out = String::with_capacity(words.len());
    let mut rest = words;
    while let Some(at) = rest.find(MARK) {
        out.push_str(&rest[..at]);
        out.push_str("[removed]");
        let mark = &rest[at..];
        // A title that was cut may hold only the beginning of one.
        let end = mark
            .find(|c: char| c == '>' || c.is_whitespace())
            .map_or(mark.len(), |end| {
                end + usize::from(mark[end..].starts_with('>'))
            });
        rest = &mark[end..];
    }
    out.push_str(rest);
    out
}

/// The title of a note as it is read.
pub(crate) fn title_of(note: &CompanionNote) -> String {
    readable(&note.display_title())
}

/// `1 note`, `3 notes`: the words of a count, never `(s)`.
pub(crate) fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The lines of the content, without their list marks.
pub(crate) fn content_lines(content: &str) -> Vec<String> {
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            line.strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .or_else(|| line.strip_prefix("• "))
                .unwrap_or(line)
                .to_owned()
        })
        .collect()
}

/// What differs between the version an adjustment replaced and the note now.
pub(crate) fn changed_since(note: &CompanionNote, turn: &NoteTurn) -> Option<Changed> {
    let previous = turn.previous.as_ref()?;
    let before = content_lines(&previous.content_markdown);
    let lines = note
        .content_markdown
        .as_deref()
        .map(content_lines)
        .unwrap_or_default()
        .iter()
        .enumerate()
        .filter(|(_, line)| !before.contains(line))
        .map(|(at, _)| at)
        .collect();
    Some(Changed {
        note: note.id.clone(),
        title: note.title.as_deref() != Some(previous.title.as_str()),
        summary: note.summary.as_deref() != Some(previous.summary.as_str()),
        tags: note.tags != previous.tags,
        lines,
    })
}

/// The text of a note as the first answer of a new feature (`N244`): the developer's words as the
/// Scribe organized them. Nothing is sent until the developer sends it.
pub(crate) fn feature_seed(note: &CompanionNote) -> String {
    let mut text = note.display_title();
    if let Some(summary) = &note.summary {
        text.push_str("\n\n");
        text.push_str(summary);
    }
    if let Some(content) = note.content_markdown.as_deref() {
        let lines = content_lines(content);
        if !lines.is_empty() {
            text.push('\n');
            for line in lines {
                text.push_str("\n- ");
                text.push_str(&line);
            }
        }
    }
    text
}

#[derive(Debug, Clone)]
pub(crate) enum NotesAction {
    Capture,
    Open(String),
    Close,
    ToggleTag(NoteTag),
    ToggleSource(NoteSource),
    ClearFilters,
    SetProject(Option<String>),
    CaptureInto(String),
    ToggleArchived,
    ToggleRaw,
    Pin(String),
    Archive(String),
    Retry(String),
    Cancel(String),
    SendRefine,
    Suggest(String),
    Undo,
    ArmDelete(String),
    DisarmDelete,
    ConfirmDelete,
    StartReview,
    LeaveReview,
    Decide(Verdict),
    StartFeature(String),
    OpenFeature(String),
    PanelTab(PanelTab),
    ToggleFailure,
}

/// A way out of Notes that needs the note's project open.
#[derive(Debug, Clone)]
pub(crate) enum Going {
    Feature { text: String, note: String },
    OpenFeature(String),
    Logs(String),
    Pipeline,
}

/// What the core, or the demonstration, is asked to do.
#[derive(Debug, Clone)]
pub(crate) enum Op {
    Read,
    Capture { project: String, text: String },
    Refine { note: String, message: String },
    Retry(String),
    Seen(String),
    Pin(String, bool),
    Archive(String, bool),
    Undo(String),
    Delete(String),
}

struct Reading {
    snapshot: NotesSnapshot,
    history: Vec<NoteTurn>,
    scribe_model: Option<String>,
    sent_capture: Option<String>,
    sent_refine: Option<String>,
    captured: Option<String>,
    error: Option<String>,
}

impl AppModel {
    pub(crate) fn refresh_notes(&mut self, cx: &mut Context<Self>) {
        self.run_notes(Op::Read, cx);
    }

    /// The project the next capture goes to: the chosen one, or the one that is open.
    pub(crate) fn capture_project(&self, cx: &gpui::App) -> Option<String> {
        self.notes
            .capture_project
            .clone()
            .filter(|id| self.note_project_name(id).is_some())
            .or_else(|| self.open_project_id(cx))
    }

    pub(crate) fn note_project_name(&self, id: &str) -> Option<String> {
        self.projects_sidebar
            .projects
            .iter()
            .find(|entry| entry.project.id == id)
            .map(|entry| entry.project.name.clone())
    }

    pub(crate) fn notes_action(&mut self, action: NotesAction, cx: &mut Context<Self>) {
        match action {
            NotesAction::Capture => self.capture_note(cx),
            NotesAction::Open(id) => self.open_note(&id, cx),
            NotesAction::Close => self.close_note(cx),
            NotesAction::ToggleTag(tag) => {
                self.notes.tag = (self.notes.tag != Some(tag)).then_some(tag);
                cx.notify();
            }
            NotesAction::ToggleSource(source) => {
                self.notes.source = (self.notes.source != Some(source)).then_some(source);
                cx.notify();
            }
            NotesAction::ClearFilters => {
                self.notes.tag = None;
                self.notes.source = None;
                cx.notify();
            }
            NotesAction::SetProject(project) => self.filter_notes(project, cx),
            NotesAction::CaptureInto(project) => {
                self.notes.capture_project = Some(project);
                cx.notify();
            }
            NotesAction::ToggleArchived => {
                self.notes.archived_open = !self.notes.archived_open;
                cx.notify();
            }
            NotesAction::ToggleRaw => {
                self.notes.raw_open = !self.notes.raw_open;
                cx.notify();
            }
            NotesAction::Pin(id) => {
                if let Some(note) = self.notes.note(&id) {
                    let op = Op::Pin(id, !note.pinned);
                    self.run_notes(op, cx);
                }
            }
            NotesAction::Archive(id) => {
                if let Some(note) = self.notes.note(&id) {
                    let op = Op::Archive(id, !note.archived);
                    self.run_notes(op, cx);
                }
            }
            NotesAction::Retry(id) => {
                if self.notes.running_turn(&id).is_none() {
                    self.run_notes(Op::Retry(id), cx);
                }
            }
            NotesAction::Cancel(turn) => {
                if let Some(core) = &self.core {
                    core.notes_scribe().cancel(&turn);
                }
                cx.notify();
            }
            NotesAction::SendRefine => {
                let message = self.notes.refine.read(cx).value().to_owned();
                self.refine_note(message, cx);
            }
            NotesAction::Suggest(message) => self.refine_note(message, cx),
            NotesAction::Undo => {
                if let Some(id) = self.notes.open.clone() {
                    self.notes.changed = None;
                    self.run_notes(Op::Undo(id), cx);
                }
            }
            NotesAction::ArmDelete(id) => {
                self.notes.confirm_delete = Some(id);
                cx.notify();
            }
            NotesAction::DisarmDelete => {
                self.notes.confirm_delete = None;
                if let Some(review) = &mut self.notes.review {
                    review.confirming = false;
                }
                cx.notify();
            }
            NotesAction::ConfirmDelete => {
                let Some(id) = self.notes.confirm_delete.take() else {
                    return;
                };
                let reviewing = self
                    .notes
                    .review
                    .as_mut()
                    .filter(|r| r.current() == Some(&id));
                match reviewing {
                    Some(review) => {
                        review.confirming = true;
                        self.decide_in_review(Verdict::Delete, cx);
                    }
                    None => self.delete_note(id, cx),
                }
            }
            NotesAction::StartReview => self.start_review(cx),
            NotesAction::LeaveReview => self.leave_review(cx),
            NotesAction::Decide(verdict) => self.decide_in_review(verdict, cx),
            NotesAction::StartFeature(id) => self.start_feature_from_note(&id, cx),
            NotesAction::OpenFeature(id) => self.open_note_feature(&id, cx),
            NotesAction::PanelTab(tab) => {
                if self.notes.panel_tab != tab {
                    self.notes.panel_tab = tab;
                    self.notes.tab_since = Some(Instant::now());
                    self.notes.panel_scroll.set_offset(Default::default());
                    cx.notify();
                }
            }
            NotesAction::ToggleFailure => {
                self.notes.failure_open = !self.notes.failure_open;
                cx.notify();
            }
        }
    }

    fn capture_note(&mut self, cx: &mut Context<Self>) {
        let text = self.notes.capture.read(cx).value().to_owned();
        let Some(project) = self.capture_project(cx) else {
            self.push_header_notice(
                HeaderNoticeKind::Warning,
                "Open a project before writing a note.",
                cx,
            );
            return;
        };
        if self.notes.busy || text.trim().is_empty() {
            return;
        }
        // The new note shows: filters that would hide it step aside.
        self.notes.tag = None;
        self.notes.source = None;
        if self.notes.filter.as_ref().is_some_and(|f| f != &project) {
            self.notes.filter = None;
        }
        self.run_notes(Op::Capture { project, text }, cx);
    }

    fn refine_note(&mut self, message: String, cx: &mut Context<Self>) {
        let Some(note) = self
            .notes
            .open
            .as_deref()
            .and_then(|id| self.notes.note(id))
        else {
            return;
        };
        if self.notes.busy
            || note.status != NoteStatus::Ready
            || self.notes.running_turn(&note.id).is_some()
            || message.trim().is_empty()
        {
            return;
        }
        let note = note.id.clone();
        self.notes.changed = None;
        self.run_notes(Op::Refine { note, message }, cx);
    }

    /// The wall shows one project, or all of them; the next capture goes to the one shown.
    pub(crate) fn filter_notes(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        if self.notes.filter == project {
            return;
        }
        // The box follows the filter, and the open project when there is none.
        self.notes.capture_project.clone_from(&project);
        self.notes.filter = project;
        self.notes.refiltered = (!crate::motion::reduced_motion()).then(Instant::now);
        self.notes.wall.scroll_to(Default::default());
        cx.notify();
    }

    pub(crate) fn open_note(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(note) = self.notes.note(id) else {
            return;
        };
        let was_new = note.is_new;
        let from = self.notes.places.borrow().get(id).copied();
        self.notes.zoom = from
            .filter(|_| !crate::motion::reduced_motion() && self.notes.open.is_none())
            .map(|from| Zoom {
                note: id.to_owned(),
                from,
                since: Instant::now(),
                back: false,
            });
        self.keep_refine_draft(id, cx);
        self.notes.open = Some(id.to_owned());
        self.notes.selected = Some(id.to_owned());
        self.notes.raw_open = false;
        self.notes.failure_open = false;
        self.notes.confirm_delete = None;
        self.notes.changed = None;
        self.notes.search_open = false;
        self.notes.page_scroll.set_offset(Default::default());
        if was_new {
            self.run_notes(Op::Seen(id.to_owned()), cx);
        } else {
            self.refresh_notes(cx);
        }
        cx.notify();
    }

    /// Each note keeps what was written to the Scribe and not sent.
    fn keep_refine_draft(&mut self, next: &str, cx: &mut Context<Self>) {
        if self.notes.refine_of.as_deref() == Some(next) {
            return;
        }
        let written = self.notes.refine.read(cx).value().to_owned();
        if let Some(before) = self.notes.refine_of.replace(next.to_owned()) {
            if written.is_empty() {
                self.notes.refine_drafts.remove(&before);
            } else {
                self.notes.refine_drafts.insert(before, written);
            }
        }
        let kept = self.notes.refine_drafts.remove(next).unwrap_or_default();
        self.notes
            .refine
            .update(cx, |input, cx| input.set_value(kept, cx));
    }

    pub(crate) fn close_note(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.notes.open.take() else {
            return;
        };
        self.notes.confirm_delete = None;
        self.notes.changed = None;
        let card = self.notes.places.borrow().get(&id).copied();
        match card.filter(|_| !crate::motion::reduced_motion()) {
            Some(from) => {
                self.notes.zoom = Some(Zoom {
                    note: id,
                    from,
                    since: Instant::now(),
                    back: true,
                });
            }
            None => {
                self.notes.zoom = None;
                self.notes.glow.insert(id, Instant::now());
            }
        }
        cx.notify();
    }

    pub(crate) fn start_review(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self
            .notes
            .new_notes()
            .iter()
            .map(|note| note.id.clone())
            .collect();
        if ids.is_empty() {
            self.push_header_notice(
                HeaderNoticeKind::Notice,
                "Nothing new: every note here has been seen.",
                cx,
            );
            return;
        }
        self.drop_review(cx);
        self.notes.open = None;
        self.notes.zoom = None;
        self.notes.confirm_delete = None;
        self.notes.raw_open = false;
        let now = Instant::now();
        self.notes.review = Some(Review {
            ids,
            at: 0,
            tally: Tally::default(),
            confirming: false,
            opened: now,
            leaving: None,
            entered: now,
        });
        self.notes.review_scroll.set_offset(Default::default());
        self.follow_review(cx);
        cx.notify();
    }

    pub(crate) fn leave_review(&mut self, cx: &mut Context<Self>) {
        if self.notes.review.is_some() {
            self.drop_review(cx);
            self.notes.confirm_delete = None;
            self.refresh_notes(cx);
            cx.notify();
        }
    }

    /// Ends the review; a card on its way out is still decided.
    pub(crate) fn drop_review(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.notes.review.take() else {
            return;
        };
        if let Some((verdict, _)) = review.leaving
            && let Some(id) = review.current()
        {
            self.apply_verdict(id, verdict, cx);
        }
    }

    /// The panel follows the note under review.
    fn follow_review(&mut self, cx: &mut Context<Self>) {
        let current = self
            .notes
            .review
            .as_ref()
            .and_then(Review::current)
            .map(str::to_owned);
        if let Some(id) = current {
            self.notes.selected = Some(id);
            self.refresh_notes(cx);
        }
    }

    fn decide_in_review(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        let Some(review) = &mut self.notes.review else {
            return;
        };
        let Some(id) = review.current().map(str::to_owned) else {
            return;
        };
        if review.leaving.is_some() {
            return;
        }
        match verdict {
            Verdict::Delete if !review.confirming => {
                review.confirming = true;
                cx.notify();
                return;
            }
            Verdict::Feature => {
                review.tally.features += 1;
                self.start_feature_from_note(&id, cx);
                self.advance_review(cx);
                return;
            }
            _ => {}
        }
        match verdict {
            Verdict::Keep => review.tally.kept += 1,
            Verdict::Pin => review.tally.pinned += 1,
            Verdict::Archive => review.tally.archived += 1,
            Verdict::Delete => review.tally.deleted += 1,
            Verdict::Feature => {}
        }
        review.confirming = false;
        if crate::motion::reduced_motion() {
            // On to the next card before the note changes, or it would be passed over twice.
            self.advance_review(cx);
            self.apply_verdict(&id, verdict, cx);
            return;
        }
        let since = Instant::now();
        review.leaving = Some((verdict, since));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CARD_LEAVES).await;
            this.update(cx, |model, cx| {
                let still = model
                    .notes
                    .review
                    .as_ref()
                    .and_then(|r| r.leaving)
                    .is_some_and(|(_, at)| at == since);
                if still {
                    model.settle_review(cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Decides the card on its way out and brings the next one.
    pub(crate) fn settle_review(&mut self, cx: &mut Context<Self>) {
        let Some(review) = &self.notes.review else {
            return;
        };
        let Some((verdict, _)) = review.leaving else {
            return;
        };
        let Some(id) = review.current().map(str::to_owned) else {
            return;
        };
        self.advance_review(cx);
        self.apply_verdict(&id, verdict, cx);
    }

    fn apply_verdict(&mut self, id: &str, verdict: Verdict, cx: &mut Context<Self>) {
        let op = match verdict {
            Verdict::Keep => Op::Seen(id.to_owned()),
            Verdict::Pin => Op::Pin(id.to_owned(), true),
            Verdict::Archive => Op::Archive(id.to_owned(), true),
            Verdict::Delete => Op::Delete(id.to_owned()),
            Verdict::Feature => return,
        };
        self.run_notes(op, cx);
    }

    fn advance_review(&mut self, cx: &mut Context<Self>) {
        let Some(review) = &mut self.notes.review else {
            return;
        };
        review.at += 1;
        review.leaving = None;
        review.confirming = false;
        review.entered = Instant::now();
        // A note deleted elsewhere in the meantime is passed over.
        while review
            .current()
            .is_some_and(|id| !self.notes.snapshot.notes.iter().any(|note| note.id == id))
        {
            review.at += 1;
        }
        self.notes.raw_open = false;
        self.notes.review_scroll.set_offset(Default::default());
        self.follow_review(cx);
        cx.notify();
    }

    fn delete_note(&mut self, id: String, cx: &mut Context<Self>) {
        if self.notes.running_turn(&id).is_some() {
            return;
        }
        if self.notes.open.as_deref() == Some(id.as_str()) {
            self.notes.open = None;
            self.notes.zoom = None;
        }
        if self.notes.selected.as_deref() == Some(id.as_str()) {
            self.notes.selected = None;
        }
        self.run_notes(Op::Delete(id), cx);
    }

    /// "Start a feature" (`R122`, `N157`): the Forge's creation opens with the note's text as the
    /// first answer. The note gets its link when the developer sends it.
    pub(crate) fn start_feature_from_note(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(note) = self.notes.note(id) else {
            return;
        };
        if note.status != NoteStatus::Ready || self.notes.snapshot.features.contains_key(id) {
            return;
        }
        let (project, text) = (note.project_id.clone(), feature_seed(note));
        if note.is_new {
            self.run_notes(Op::Seen(id.to_owned()), cx);
        }
        let going = Going::Feature {
            text,
            note: id.to_owned(),
        };
        self.go_in_project(project, going, cx);
    }

    /// "Open in Forge": the feature the note became.
    fn open_note_feature(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(note) = self.notes.note(id) else {
            return;
        };
        let Some(feature) = self.notes.snapshot.features.get(id) else {
            return;
        };
        let going = Going::OpenFeature(feature.feature_id.clone());
        self.go_in_project(note.project_id.clone(), going, cx);
    }

    /// "View in Logs" and "View in Pipelines": of the project the note is in.
    pub(crate) fn see_note_run(&mut self, id: &str, run: Option<String>, cx: &mut Context<Self>) {
        let Some(note) = self.notes.note(id) else {
            return;
        };
        let going = run.map_or(Going::Pipeline, Going::Logs);
        self.go_in_project(note.project_id.clone(), going, cx);
    }

    /// Goes there now, or once the project is open.
    fn go_in_project(&mut self, project: String, going: Going, cx: &mut Context<Self>) {
        self.notes.zoom = None;
        if !matches!(going, Going::Logs(_) | Going::Pipeline) {
            self.notes.open = None;
        }
        if self.open_project_id(cx).as_deref() == Some(project.as_str()) {
            self.arrive_from_notes(going, cx);
            return;
        }
        let Some(path) = self.project_path(&project) else {
            self.push_header_notice(
                HeaderNoticeKind::Warning,
                "This project is not in the list any more.",
                cx,
            );
            return;
        };
        self.notes.pending = Some((project.clone(), going));
        self.switch_project_preserving_place(&project, path, cx);
        if self.workspace_backend.is_none() {
            self.notes_project_opened(&project, cx);
        }
    }

    fn arrive_from_notes(&mut self, going: Going, cx: &mut Context<Self>) {
        match going {
            Going::Feature { text, note } => {
                self.select_view(AppView::Forge, cx);
                self.begin_feature(Some((text, Some(note))), None, cx);
            }
            Going::OpenFeature(feature) => self.show_in_forge(&feature, cx),
            Going::Logs(run) => self.see_run_in_logs(&run, cx),
            Going::Pipeline => {
                self.select_view(AppView::Agents, cx);
                self.open_pipeline_in_v4(NOTES_PIPELINE.to_owned(), None, cx);
            }
        }
    }

    fn project_path(&self, project: &str) -> Option<String> {
        self.projects_sidebar
            .projects
            .iter()
            .find(|entry| entry.project.id == project)
            .map(|entry| entry.project.workspace_path.clone())
    }

    /// Called once a project is open: a way that needed it goes on.
    pub(crate) fn notes_project_opened(&mut self, project: &str, cx: &mut Context<Self>) {
        if let Some((wanted, going)) = self.notes.pending.take()
            && wanted == project
        {
            self.arrive_from_notes(going, cx);
        }
    }

    /// Arriving on the screen: the capture box has the focus, the cards come in, and "from the
    /// Home" it opens on the review (`R125`).
    pub(crate) fn enter_notes(&mut self, cx: &mut Context<Self>) {
        self.notes.arrived = (!crate::motion::reduced_motion()).then(Instant::now);
        self.notes.zoom = None;
        self.notes.search_open = false;
        self.notes.wants_focus = true;
        self.notes.capture_project.clone_from(&self.notes.filter);
        self.refresh_notes(cx);
    }

    /// The capture box is ready as the screen opens (`R116`), unless something covers the wall.
    pub(crate) fn focus_capture(&mut self, window: &mut Window, cx: &gpui::App) {
        if std::mem::take(&mut self.notes.wants_focus)
            && self.notes.open.is_none()
            && self.notes.review.is_none()
        {
            gpui::Focusable::focus_handle(self.notes.capture.read(cx), cx).focus(window);
        }
    }

    /// `Esc`, one step out at a time. `false` when there is nothing left to leave.
    pub(crate) fn escape_notes(&mut self, cx: &mut Context<Self>) -> bool {
        if self.notes.search_open {
            self.clear_note_search(cx);
            return true;
        }
        if self.notes.confirm_delete.is_some()
            || self.notes.review.as_ref().is_some_and(|r| r.confirming)
        {
            self.notes_action(NotesAction::DisarmDelete, cx);
            return true;
        }
        // The Home led here: `Esc` goes back there before it goes out of the review (`R125`).
        if self.is_where_home_led() {
            return false;
        }
        if self.notes.review.is_some() {
            self.leave_review(cx);
            return true;
        }
        if self.notes.open.is_some() {
            self.close_note(cx);
            return true;
        }
        if self.notes.filtering() {
            self.notes_action(NotesAction::ClearFilters, cx);
            return true;
        }
        if self.notes.filter.is_some() {
            self.filter_notes(None, cx);
            return true;
        }
        false
    }

    pub(crate) fn clear_note_search(&mut self, cx: &mut Context<Self>) {
        self.notes.search.update(cx, |input, cx| input.clear(cx));
        self.notes.query.clear();
        self.notes.search_open = false;
        cx.notify();
    }

    /// Opens what the search found, out of whatever covers the wall.
    pub(crate) fn open_found_note(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(note) = self.notes.note(id) else {
            return;
        };
        let (archived, project) = (note.archived, note.project_id.clone());
        self.clear_note_search(cx);
        self.drop_review(cx);
        self.notes.tag = None;
        self.notes.source = None;
        if archived {
            self.notes.archived_open = true;
        }
        if self.notes.filter.as_ref().is_some_and(|f| f != &project) {
            self.notes.filter = None;
        }
        // The card is not drawn yet: the page comes in without growing from it.
        self.notes.places.borrow_mut().remove(id);
        self.notes.open = None;
        self.open_note(id, cx);
    }

    fn run_notes(&mut self, op: Op, cx: &mut Context<Self>) {
        #[cfg(any(test, feature = "visual-qa"))]
        if self.notes.demo {
            demo::carry_out(self, op, cx);
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        let background = matches!(op, Op::Read);
        if background && (self.notes.busy || self.notes.reading) {
            self.notes.read_again = true;
            return;
        }
        if !background && self.notes.busy {
            // Marks, decisions and Undo wait; a capture or an adjustment keeps its text in the
            // box, to be sent again.
            if !matches!(op, Op::Capture { .. } | Op::Refine { .. }) {
                self.notes.queued.push_back(op);
            }
            return;
        }
        self.notes.busy = !background;
        self.notes.reading = background;
        self.notes.generation += 1;
        if !background {
            self.notes.error = None;
        }
        let generation = self.notes.generation;
        let shown = self.notes.shown().map(|note| note.id.clone());
        let project_of: HashMap<String, (String, u64)> = self
            .notes
            .snapshot
            .notes
            .iter()
            .map(|note| (note.id.clone(), (note.project_id.clone(), note.revision)))
            .collect();
        let runtime = core.runtime_handle().clone();
        let asked = shown.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn_blocking(move || -> Result<Reading, String> {
                    let service = CompanionNotesService::new(core.persistence().clone());
                    let scribe = core.notes_scribe();
                    let key = uuid::Uuid::new_v4().to_string();
                    let target = |id: &str| {
                        project_of
                            .get(id)
                            .cloned()
                            .ok_or_else(|| "This note is gone.".to_owned())
                    };
                    let mut sent_capture = None;
                    let mut sent_refine = None;
                    let mut captured = None;
                    let outcome: Result<(), String> = (|| {
                        let failed =
                            |e: ikore_core::persistence_service::PersistenceServiceError| {
                                e.to_string()
                            };
                        match op {
                            Op::Read => {}
                            Op::Capture { project, text } => {
                                let note = scribe
                                    .capture(CaptureNoteRequest {
                                        project_id: project,
                                        request_id: key,
                                        raw_input: text.clone(),
                                        source_type: NoteSource::Text,
                                    })
                                    .map_err(failed)?;
                                captured = Some(note.id);
                                sent_capture = Some(text);
                            }
                            Op::Refine { note, message } => {
                                let (project, revision) = target(&note)?;
                                scribe
                                    .refine(&project, &note, revision, &key, &message)
                                    .map_err(failed)?;
                                sent_refine = Some(message);
                            }
                            Op::Retry(note) => {
                                let (project, revision) = target(&note)?;
                                scribe
                                    .retry_structure(&project, &note, revision, &key)
                                    .map_err(failed)?;
                            }
                            Op::Seen(note) => {
                                let (project, _) = target(&note)?;
                                scribe.mark_seen(&project, &note).map_err(failed)?;
                            }
                            Op::Pin(note, pinned) => {
                                let (project, _) = target(&note)?;
                                scribe.set_pinned(&project, &note, pinned).map_err(failed)?;
                            }
                            Op::Archive(note, archived) => {
                                let (project, _) = target(&note)?;
                                scribe
                                    .set_archived(&project, &note, archived)
                                    .map_err(failed)?;
                            }
                            Op::Undo(note) => {
                                let (project, revision) = target(&note)?;
                                scribe
                                    .undo_refine(&project, &note, revision)
                                    .map_err(failed)?;
                            }
                            Op::Delete(note) => {
                                let (project, revision) = target(&note)?;
                                service.delete(&project, &note, revision).map_err(failed)?;
                            }
                        }
                        Ok(())
                    })();
                    let snapshot = service.all().map_err(|e| e.to_string())?;
                    let found = asked
                        .as_ref()
                        .and_then(|id| snapshot.notes.iter().find(|note| &note.id == id));
                    let (history, scribe_model) = match found {
                        Some(note) => (
                            service
                                .history(&note.project_id, &note.id)
                                .map_err(|e| e.to_string())?,
                            service
                                .scribe_model(&note.project_id)
                                .map_err(|e| e.to_string())?,
                        ),
                        None => (Vec::new(), None),
                    };
                    Ok(Reading {
                        snapshot,
                        history,
                        scribe_model,
                        sent_capture,
                        sent_refine,
                        captured,
                        error: outcome.err(),
                    })
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            let _ = this.update(cx, |model, cx| {
                if model.notes.generation != generation {
                    return;
                }
                model.notes.busy = false;
                model.notes.reading = false;
                match result {
                    Ok(reading) => {
                        let shown_then = shown.clone();
                        model.take_notes(reading.snapshot, cx);
                        if model.notes.shown().map(|n| n.id.clone()) == shown_then {
                            model.take_history(
                                shown_then,
                                reading.history,
                                reading.scribe_model,
                                cx,
                            );
                        } else {
                            model.notes.read_again = true;
                        }
                        if let Some(text) = reading.sent_capture {
                            clear_if_unchanged(&model.notes.capture, &text, cx);
                        }
                        if let Some(message) = reading.sent_refine {
                            clear_if_unchanged(&model.notes.refine, &message, cx);
                        }
                        if let Some(id) = reading.captured {
                            model.arrived_on_wall(&id, cx);
                        }
                        if let Some(error) = &reading.error {
                            model.push_header_notice(HeaderNoticeKind::Warning, error.clone(), cx);
                        }
                        model.notes.error = reading.error;
                    }
                    Err(error) => {
                        // The wall says it while it has nothing to show; over notes already read,
                        // and for what was asked, a notice does.
                        if !background || (model.notes.loaded && model.notes.error.is_none()) {
                            model.push_header_notice(HeaderNoticeKind::Warning, error.clone(), cx);
                        }
                        model.notes.error = Some(error);
                    }
                }
                if let Some(next) = model.notes.queued.pop_front() {
                    model.run_notes(next, cx);
                } else if std::mem::take(&mut model.notes.read_again) {
                    model.refresh_notes(cx);
                }
                cx.notify();
            });
        })
        .detach();
        if !background {
            cx.notify();
        }
    }

    /// A new reading: what finished since the last one is told, and the Home counts again.
    pub(crate) fn take_notes(&mut self, snapshot: NotesSnapshot, cx: &mut Context<Self>) {
        let running = std::mem::take(&mut self.notes.snapshot.running);
        let loaded = self.notes.loaded;
        self.notes.snapshot = snapshot;
        self.notes.loaded = true;
        if loaded {
            self.report_finished_notes(&running, cx);
        }
        if let Some(id) = self.notes.selected.clone()
            && self.notes.note(&id).is_none()
        {
            self.notes.selected = None;
        }
        if let Some(id) = self.notes.open.clone()
            && self.notes.note(&id).is_none()
        {
            self.notes.open = None;
        }
        // A spoken note organized before the reading that first shows it.
        if let Some(Spoken::Organizing(id)) = self.notes.spoken.clone()
            && !self.notes.snapshot.running.contains_key(&id)
            && let Some(status) = self.notes.note(&id).map(|note| note.status)
        {
            self.note_saved(status == NoteStatus::Ready, cx);
        }
        // The note under review was deleted elsewhere: the next one comes.
        let gone = self.notes.review.as_ref().is_some_and(|review| {
            review.leaving.is_none()
                && review
                    .current()
                    .is_some_and(|id| self.notes.note(id).is_none())
        });
        if gone {
            self.advance_review(cx);
        }
        self.derive_home();
    }

    /// The turns of the shown note; an adjustment that just finished lights what it changed.
    pub(crate) fn take_history(
        &mut self,
        of: Option<String>,
        history: Vec<NoteTurn>,
        scribe_model: Option<String>,
        cx: &mut Context<Self>,
    ) {
        use ikore_core::companion_notes::NoteTurnKind::Refine;
        let finished = |turns: &[NoteTurn]| {
            turns
                .iter()
                .filter(|t| t.kind == Refine && t.status == "completed")
                .count()
        };
        let same = self.notes.history_of == of;
        let before = finished(&self.notes.history);
        self.notes.scribe_model = scribe_model;
        self.notes.history_of = of.clone();
        self.notes.history = history;
        if !same || finished(&self.notes.history) <= before {
            return;
        }
        let changed = of
            .as_deref()
            .and_then(|id| self.notes.note(id))
            .zip(self.notes.history.iter().rev().find(|t| t.kind == Refine))
            .and_then(|(note, turn)| changed_since(note, turn));
        if let Some(changed) = changed {
            self.light_changes(changed, cx);
        }
    }

    pub(crate) fn light_changes(&mut self, changed: Changed, cx: &mut Context<Self>) {
        let since = Instant::now();
        self.notes.changed = Some((changed, since));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HIGHLIGHT_HOLDS).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    /// A note entered the wall: it pops in, whatever project it is of.
    pub(crate) fn arrived_on_wall(&mut self, id: &str, cx: &mut Context<Self>) {
        if !crate::motion::reduced_motion() {
            self.notes.popped.insert(id.to_owned(), Instant::now());
        }
        self.notes.wall.scroll_to(Default::default());
        cx.notify();
    }

    /// One activity line per Scribe turn that finished since the last reading, a header notice
    /// when the developer is not looking at Notes, and the glow of a note that became ready.
    pub(crate) fn report_finished_notes(
        &mut self,
        before: &HashMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        let finished: Vec<(String, NoteStatus, u64, String)> = before
            .keys()
            .filter(|id| !self.notes.snapshot.running.contains_key(*id))
            .filter_map(|id| self.notes.note(id))
            .map(|note| {
                (
                    note.id.clone(),
                    note.status,
                    note.revision,
                    note.display_title(),
                )
            })
            .collect();
        let watching = self.active_view() == AppView::Notes;
        for (id, status, revision, title) in finished {
            self.notes.glow.insert(id.clone(), Instant::now());
            if self.notes.spoken == Some(Spoken::Organizing(id.clone())) {
                self.note_saved(status == NoteStatus::Ready, cx);
            }
            match status {
                NoteStatus::Ready => {
                    let line = if revision <= 2 {
                        format!("Note ready: {title}")
                    } else {
                        format!("Note updated: {title}")
                    };
                    if !watching {
                        self.push_header_notice(HeaderNoticeKind::Notice, line, cx);
                    }
                }
                NoteStatus::Failed => {
                    if !watching {
                        self.push_header_notice(
                            HeaderNoticeKind::Warning,
                            "A note could not be organized. Its text is saved; open Notes to \
                             try again.",
                            cx,
                        );
                    }
                }
                NoteStatus::Structuring => {}
            }
        }
    }

    /// The voice note is in: "Note saved", which leaves by itself.
    pub(crate) fn note_saved(&mut self, ready: bool, cx: &mut Context<Self>) {
        if !ready {
            self.notes.spoken = None;
            return;
        }
        let since = Instant::now();
        self.notes.spoken = Some(Spoken::Saved(since));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVED_STAYS).await;
            this.update(cx, |model, cx| {
                if model.notes.spoken == Some(Spoken::Saved(since)) {
                    model.notes.spoken = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

/// Clears a composer only if it still holds what was sent: the developer may already be typing
/// the next thought.
pub(crate) fn clear_if_unchanged(
    input: &Entity<NativeTextInput>,
    sent: &str,
    cx: &mut Context<AppModel>,
) {
    if input.read(cx).value() == sent {
        input.update(cx, |input, cx| input.clear(cx));
    }
}

#[cfg(test)]
#[path = "../notes_v4_core_tests.rs"]
mod core_tests;
#[cfg(test)]
#[path = "../notes_v4_tests.rs"]
mod tests;
