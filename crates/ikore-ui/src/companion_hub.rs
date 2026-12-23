//! The Companion over every project (Feature 28, 4E): what the tab and the floating chat list,
//! filter and search, the conversation the tab shows, and "Ask Companion". The host keeps the
//! conversations and runs the read-only tools; this is their presentation.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Utc};
use gpui::{
    AppContext as _, Bounds, Context, Entity, ListAlignment, ListState, Pixels, ScrollHandle,
    SharedString, Task, px,
};
use ikore_core::chat_service::{ChatExecutionTargetRequest, ConversationMark};
use ikore_core::companion_reach::{
    Attachment, AttachmentKind, CompanionSettings, ConversationSummary, Evidence, EvidenceKind,
    MessageMatch, ReachProject,
};
use ikore_core::orchestration::decisions::PendingDecisionKind;
use ikore_core::persistence_service::SessionKind;
use ikore_core::persistence_service::{Need, NeedsYouItem};

use crate::app_model::{AppModel, AppView};
use crate::text_input::NativeTextInput;

/// What the list is narrowed to by what a conversation is about (`R103`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum AttachmentFilter {
    #[default]
    All,
    Run,
    Agent,
    /// Checkpoints and questions.
    Checkpoint,
    /// Quota and failure alerts.
    Alert,
    None,
}

impl AttachmentFilter {
    pub(crate) const ALL_FILTERS: [Self; 6] = [
        Self::All,
        Self::Run,
        Self::Agent,
        Self::Checkpoint,
        Self::Alert,
        Self::None,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Run => "Run",
            Self::Agent => "Agent",
            Self::Checkpoint => "Checkpoint",
            Self::Alert => "Alert",
            Self::None => "No attachment",
        }
    }

    pub(crate) fn takes(self, attachments: &[Attachment]) -> bool {
        let has = |kinds: &[AttachmentKind]| {
            attachments
                .iter()
                .any(|attachment| kinds.contains(&attachment.kind))
        };
        match self {
            Self::All => true,
            Self::Run => has(&[AttachmentKind::Run]),
            Self::Agent => has(&[AttachmentKind::Agent]),
            Self::Checkpoint => has(&[AttachmentKind::Checkpoint, AttachmentKind::Question]),
            Self::Alert => has(&[AttachmentKind::Alert]),
            Self::None => attachments.is_empty(),
        }
    }
}

/// The groups of the list, in order (`QC2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ListGroup {
    Pinned,
    Today,
    Yesterday,
    ThisWeek,
    Earlier,
    Archived,
}

impl ListGroup {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Pinned => "Pinned",
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::ThisWeek => "This week",
            Self::Earlier => "Earlier",
            Self::Archived => "Archived",
        }
    }
}

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ListRow {
    Group { group: ListGroup, count: usize },
    Conversation(String),
    Match(usize),
    Empty(&'static str),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CompanionPanelTab {
    #[default]
    Conversation,
    Scope,
}

/// The day a moment falls on, where the developer is.
pub(crate) fn local_day(at: &str) -> Option<NaiveDate> {
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|at| at.with_timezone(&Local).date_naive())
}

pub(crate) fn group_of(conversation: &ConversationSummary, today: NaiveDate) -> ListGroup {
    if conversation.archived {
        return ListGroup::Archived;
    }
    if conversation.pinned {
        return ListGroup::Pinned;
    }
    let Some(day) = local_day(&conversation.updated_at) else {
        return ListGroup::Earlier;
    };
    let age = today.signed_duration_since(day).num_days();
    if age <= 0 {
        ListGroup::Today
    } else if age == 1 {
        ListGroup::Yesterday
    } else if age < 7 {
        ListGroup::ThisWeek
    } else {
        ListGroup::Earlier
    }
}

/// The time a row shows: the clock today, "yesterday", or the day.
pub(crate) fn when_label(at: &str, today: NaiveDate) -> String {
    let Ok(at) = DateTime::parse_from_rfc3339(at) else {
        return String::new();
    };
    let at = at.with_timezone(&Local);
    let age = today.signed_duration_since(at.date_naive()).num_days();
    match age {
        i64::MIN..=0 => at.format("%H:%M").to_string(),
        1 => "yesterday".to_owned(),
        2..=6 => at.format("%a %-d").to_string(),
        _ if at.year() == today.year() => at.format("%b %-d").to_string(),
        _ => at.format("%b %-d %Y").to_string(),
    }
}

/// The rows of the list: groups with their count, pinned first, the archive folded.
pub(crate) fn list_rows(
    conversations: &[ConversationSummary],
    filter: AttachmentFilter,
    project: Option<&str>,
    show_archived: bool,
    today: NaiveDate,
) -> Vec<ListRow> {
    let mut groups: BTreeMap<ListGroup, Vec<&ConversationSummary>> = BTreeMap::new();
    for conversation in conversations {
        let in_project = project.is_none_or(|project| {
            conversation.project_id == project
                || conversation
                    .attachments
                    .iter()
                    .any(|attachment| attachment.project_id == project)
        });
        if in_project && filter.takes(&conversation.attachments) {
            groups
                .entry(group_of(conversation, today))
                .or_default()
                .push(conversation);
        }
    }
    let mut rows = Vec::new();
    for (group, mut members) in groups {
        members.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        rows.push(ListRow::Group {
            group,
            count: members.len(),
        });
        if group != ListGroup::Archived || show_archived {
            rows.extend(
                members
                    .into_iter()
                    .map(|conversation| ListRow::Conversation(conversation.id.clone())),
            );
        }
    }
    if rows.is_empty() {
        rows.push(ListRow::Empty(
            if filter == AttachmentFilter::All && project.is_none() {
                "No conversations yet. The questions of the moment are beside."
            } else {
                "No conversation matches this filter."
            },
        ));
    }
    rows
}

pub(crate) struct CompanionHub {
    pub conversations: Vec<ConversationSummary>,
    pub projects: Vec<ReachProject>,
    pub settings: CompanionSettings,
    pub evidence: HashMap<String, BTreeMap<String, Vec<Evidence>>>,
    /// The conversation the tab shows.
    pub selected: Option<String>,
    pub filter: AttachmentFilter,
    pub project_filter: Option<String>,
    pub show_archived: bool,
    pub search_input: Option<Entity<NativeTextInput>>,
    pub query: String,
    pub matches: Option<Vec<MessageMatch>>,
    /// The message a search led to, while it glows.
    pub highlight: Option<(String, Instant)>,
    pub panel_tab: CompanionPanelTab,
    pub list: ListState,
    pub rows: Vec<ListRow>,
    /// A short line about something the app just did.
    pub notice: Option<SharedString>,
    pub confirm_delete: Option<String>,
    /// The conversation and last message the column was last taken to the end of.
    pub followed: Option<(String, String)>,
    /// A message a search found, to bring into view once.
    pub seek: Rc<RefCell<Option<String>>>,
    /// The scroll of each floating conversation, with the last message it was taken to.
    pub float_scrolls: HashMap<String, (ScrollHandle, String)>,
    /// A conversation crossing between the tab and the floating chat.
    pub flight: Option<crate::companion_flight::Flight>,
    /// Where the tab's reading column was last drawn, the far end of that crossing.
    pub reading_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The question of the moment a new tab conversation starts with.
    pub pending_question: Option<String>,
    /// A file of another project an evidence leads to, opened once its project is open.
    pub pending_file: Option<(String, String)>,
    pub loaded: bool,
    /// Visual and unit fixtures fill the hub themselves; it is never re-read.
    pub frozen: bool,
    loading: bool,
    again: bool,
    signature: u64,
    refreshed: Instant,
    task: Option<Task<()>>,
    search_task: Option<Task<()>>,
    notice_task: Option<Task<()>>,
    act_tasks: Vec<Task<()>>,
    subscriptions: Vec<gpui::Subscription>,
}

impl Default for CompanionHub {
    fn default() -> Self {
        Self {
            conversations: Vec::new(),
            projects: Vec::new(),
            settings: CompanionSettings::default(),
            evidence: HashMap::new(),
            selected: None,
            filter: AttachmentFilter::All,
            project_filter: None,
            show_archived: false,
            search_input: None,
            query: String::new(),
            matches: None,
            highlight: None,
            panel_tab: CompanionPanelTab::Conversation,
            list: ListState::new(0, ListAlignment::Top, px(200.0)),
            rows: Vec::new(),
            notice: None,
            confirm_delete: None,
            followed: None,
            seek: Rc::default(),
            float_scrolls: HashMap::new(),
            flight: None,
            reading_bounds: Rc::default(),
            pending_question: None,
            pending_file: None,
            loaded: false,
            frozen: false,
            loading: false,
            again: false,
            signature: 0,
            refreshed: Instant::now(),
            task: None,
            search_task: None,
            notice_task: None,
            act_tasks: Vec::new(),
            subscriptions: Vec::new(),
        }
    }
}

impl CompanionHub {
    pub(crate) fn summary(&self, id: &str) -> Option<&ConversationSummary> {
        self.conversations.iter().find(|item| item.id == id)
    }

    /// Projects the Companion reads, and those it does not.
    pub(crate) fn reach_counts(&self) -> (usize, usize) {
        let out = self
            .projects
            .iter()
            .filter(|project| project.excluded)
            .count();
        (self.projects.len() - out, out)
    }

    pub(crate) fn project_name(&self, id: &str) -> Option<&str> {
        self.projects
            .iter()
            .find(|project| project.id == id)
            .map(|project| project.name.as_str())
    }

    /// Rebuilds the rows when something they come from changed.
    pub(crate) fn lay_out(&mut self) {
        let today = Local::now().date_naive();
        let rows = match &self.matches {
            Some(matches) if matches.is_empty() => {
                vec![ListRow::Empty("No conversation mentions that.")]
            }
            Some(matches) => (0..matches.len()).map(ListRow::Match).collect(),
            None => list_rows(
                &self.conversations,
                self.filter,
                self.project_filter.as_deref(),
                self.show_archived,
                today,
            ),
        };
        if rows != self.rows {
            self.list.reset(rows.len());
            self.rows = rows;
        }
    }
}

/// Midnight today, where the developer is, as the host compares it.
fn start_of_today() -> DateTime<Utc> {
    let today = Local::now().date_naive();
    today
        .and_hms_opt(0, 0, 0)
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
        .map_or_else(Utc::now, |midnight| midnight.with_timezone(&Utc))
}

/// What a waiting entry is to the conversation it is attached to.
pub(crate) fn attachment_of_need(item: &NeedsYouItem) -> Attachment {
    let kind = match item.need {
        Need::Question { .. } => AttachmentKind::Question,
        Need::LoopExhausted { .. } | Need::Quota(_) => AttachmentKind::Alert,
        _ => AttachmentKind::Checkpoint,
    };
    let run = item.run.as_ref().map(|run| {
        let name = if run.pipeline_id.is_some() {
            run.name.as_str()
        } else {
            "Implementation"
        };
        format!("{name} #{}", run.number)
    });
    let label = match (&item.agent, run) {
        (Some(agent), Some(run)) => format!("{agent} \u{b7} {run}"),
        (Some(agent), None) => agent.clone(),
        (None, Some(run)) => run,
        (None, None) => crate::needs_you::words::title(item),
    };
    Attachment {
        kind,
        subject_id: item
            .run
            .as_ref()
            .map_or_else(|| item.id.clone(), |run| run.execution_id.clone()),
        project_id: item.project_id.clone(),
        label,
        need_id: Some(item.id.clone()),
        attached_at: Utc::now().to_rfc3339(),
        resolved_at: None,
    }
}

impl AppModel {
    /// Reads the Companion's own records again, off the drawing thread. It runs when a screen
    /// shows them and something moved, or at most every two seconds.
    pub(crate) fn refresh_companion(&mut self, cx: &mut Context<Self>) {
        if self.companion.frozen {
            self.companion.lay_out();
            return;
        }
        let Some(core) = self.core.clone() else {
            self.mirror_project_conversations(cx);
            return;
        };
        if self.companion.loading {
            self.companion.again = true;
            return;
        }
        self.companion.loading = true;
        self.companion.again = false;
        let shown = self.companion_shown_ids();
        let runtime = core.runtime_handle().clone();
        self.companion.task = Some(cx.spawn(async move |this, cx| {
            let read = runtime
                .spawn_blocking(move || {
                    let persistence = core.persistence();
                    let conversations = persistence.companion_conversations()?;
                    let projects = persistence.reach_projects()?;
                    let settings = persistence.companion_settings()?;
                    let mut evidence = HashMap::new();
                    for id in shown {
                        evidence.insert(id.clone(), persistence.conversation_evidence(&id)?);
                    }
                    Ok::<_, ikore_core::persistence_service::PersistenceServiceError>((
                        conversations,
                        projects,
                        settings,
                        evidence,
                    ))
                })
                .await;
            let _ = this.update(cx, |model, cx| {
                let hub = &mut model.companion;
                hub.loading = false;
                hub.refreshed = Instant::now();
                if let Ok(Ok((conversations, projects, settings, evidence))) = read {
                    hub.conversations = conversations;
                    hub.projects = projects;
                    hub.settings = settings;
                    hub.evidence.extend(evidence);
                    hub.loaded = true;
                    hub.lay_out();
                }
                if hub.again {
                    model.refresh_companion(cx);
                }
                cx.notify();
            });
        }));
    }

    /// Without a host (tests and demonstrations) the list mirrors the open project.
    fn mirror_project_conversations(&mut self, cx: &mut Context<Self>) {
        let chat = self.chat.read(cx);
        let Some(project) = chat.project_id.as_ref().map(ToString::to_string) else {
            return;
        };
        let name = self
            .companion
            .project_name(&project)
            .map(str::to_owned)
            .unwrap_or_else(|| project.clone());
        let summaries = chat
            .conversations
            .iter()
            .map(|conversation| ConversationSummary {
                id: conversation.id.clone(),
                project_id: conversation.project_id.clone(),
                project_name: name.clone(),
                title: conversation.title.clone(),
                created_at: conversation.created_at.clone(),
                updated_at: conversation.updated_at.clone(),
                pinned: chat.marks.has(ConversationMark::Pinned, &conversation.id),
                archived: chat.marks.has(ConversationMark::Archived, &conversation.id),
                attachments: Vec::new(),
                read_projects: Vec::new(),
                unread: false,
                replying: chat.is_streaming(&conversation.id),
                messages: chat.messages_for(&conversation.id).len() as u64,
            })
            .collect::<Vec<_>>();
        if summaries != self.companion.conversations {
            self.companion.conversations = summaries;
        }
        self.companion.loaded = true;
        self.companion.lay_out();
    }

    /// Conversations on screen: the tab's and the floating ones.
    fn companion_shown_ids(&self) -> Vec<String> {
        let mut ids = self
            .companion_dock
            .windows
            .iter()
            .filter_map(|window| window.conversation_id.clone())
            .collect::<Vec<_>>();
        ids.extend(self.companion.selected.clone());
        ids.sort();
        ids.dedup();
        ids
    }

    /// Tells the chat which conversations to keep through a project switch.
    pub(crate) fn keep_companion_conversations(&mut self, cx: &mut Context<Self>) {
        let kept = self
            .companion_shown_ids()
            .into_iter()
            .collect::<HashSet<_>>();
        if self.chat.read(cx).kept != kept {
            self.chat.update(cx, |chat, _| chat.kept = kept);
        }
    }

    pub(crate) fn companion_title(&self, id: &str, cx: &gpui::App) -> Option<String> {
        self.companion
            .summary(id)
            .map(|item| item.title.clone())
            .or_else(|| {
                self.chat
                    .read(cx)
                    .record(id)
                    .map(|record| record.title.clone())
            })
    }

    pub(crate) fn show_companion_notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.companion.notice = Some(text.into());
        self.companion.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |model, cx| {
                model.companion.notice = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The tab shows this conversation; a floating one stays floating until it is brought back.
    pub(crate) fn show_companion_conversation(&mut self, id: String, cx: &mut Context<Self>) {
        self.companion.selected = Some(id.clone());
        self.companion.confirm_delete = None;
        self.keep_companion_conversations(cx);
        let floating = self.floating(&id);
        let changed = self
            .chat
            .read(cx)
            .active_conversation
            .as_ref()
            .map(AsRef::as_ref)
            != Some(id.as_str());
        if changed {
            self.chat.update(cx, |chat, _| {
                if !chat.select_conversation_locally(&id) {
                    chat.active_conversation = Some(id.clone().into());
                }
            });
            self.chat_question_layout.borrow_mut().reset();
        }
        if !floating {
            self.ensure_chat_composer(&id, cx);
            self.load_chat_conversation(id.clone(), cx);
            self.mark_companion_seen(&id, cx);
        }
        self.refresh_companion(cx);
        self.schedule_session_persistence(cx);
        cx.notify();
    }

    /// Whether a bubble of the floating chat holds the conversation.
    pub(crate) fn floating(&self, id: &str) -> bool {
        self.companion_dock
            .windows
            .iter()
            .any(|window| window.conversation_id.as_deref() == Some(id))
    }

    /// The conversation the tab should show: the one it showed, or the last one used (`QC1`).
    pub(crate) fn companion_tab_conversation(&self, cx: &gpui::App) -> Option<String> {
        let exists = |id: &str| {
            self.companion.summary(id).is_some() || self.chat.read(cx).record(id).is_some()
        };
        self.companion
            .selected
            .clone()
            .filter(|id| exists(id))
            .or_else(|| {
                self.chat
                    .read(cx)
                    .active_conversation
                    .as_ref()
                    .map(ToString::to_string)
                    .filter(|id| exists(id))
            })
    }

    /// Reads the Companion again while something shows it, and keeps the tab on a
    /// conversation (`QC1`).
    pub(crate) fn observe_companion(&mut self, cx: &mut Context<Self>) {
        let tab = self.active_view() == AppView::Chat;
        let shown = tab || self.companion_dock.open;
        if !shown && self.companion.loaded {
            return;
        }
        let moved = self.companion_signature(cx);
        if !self.companion.loaded
            || moved != self.companion.signature
            || self.companion.refreshed.elapsed() >= Duration::from_secs(5)
        {
            self.companion.signature = moved;
            self.refresh_companion(cx);
        }
        self.follow_companion_replies(tab, cx);
        if tab {
            self.ensure_companion_search(cx);
            self.settle_companion_tab(cx);
            // The column's own field, never another conversation's, also after a switch.
            if let Some(id) = self.companion.selected.clone()
                && !self.floating(&id)
                && self.chat_composer_for(&id).is_none()
                && self.chat.read(cx).record(&id).is_some()
            {
                self.ensure_chat_composer(&id, cx);
            }
        }
    }

    /// The last thing at the end of a conversation: its newest message and, under it, the
    /// question a shortcut is asking.
    fn companion_end(&self, id: &str, cx: &gpui::App) -> Option<String> {
        let message = self.chat.read(cx).messages_for(id).last()?.id.clone();
        let asking = self.needs_you.asking.as_ref().filter(|asking| {
            self.companion.summary(id).is_some_and(|summary| {
                summary
                    .attachments
                    .iter()
                    .any(|attachment| attachment.need_id.as_deref() == Some(&asking.item))
            })
        });
        Some(match asking {
            Some(asking) => format!("{message}?{}", asking.item),
            None => message,
        })
    }

    /// A conversation opens at its newest message and stays there as messages arrive, and a
    /// question asked in it is brought into view.
    fn follow_companion_replies(&mut self, tab: bool, cx: &gpui::App) {
        if tab
            && let Some(id) = self.companion.selected.clone()
            && let Some(last) = self.companion_end(&id, cx)
        {
            let now = Some((id, last));
            if self.companion.followed != now {
                self.companion.followed = now;
                if self.companion.seek.borrow().is_none() {
                    self.chat_scroll.scroll_to_bottom();
                }
            }
        }
        let ends: Vec<(String, String)> = self
            .companion_dock
            .windows
            .iter()
            .filter_map(|window| {
                let id = window.conversation_id.clone()?;
                let mut end = self.companion_end(&id, cx)?;
                // A window of another size: pulled out of the row, or back into it.
                if self.companion_dock.second.as_deref() == Some(window.key.as_str()) {
                    end.push_str("|second");
                }
                Some((id, end))
            })
            .collect();
        for (id, last) in ends {
            let (scroll, followed) = self.companion.float_scrolls.entry(id).or_default();
            if *followed != last {
                *followed = last;
                scroll.scroll_to_bottom();
            }
        }
    }

    /// Changes when a reply starts or ends, or a conversation comes or goes.
    fn companion_signature(&self, cx: &gpui::App) -> u64 {
        use std::hash::{DefaultHasher, Hash as _, Hasher as _};
        let chat = self.chat.read(cx);
        let mut hasher = DefaultHasher::new();
        chat.project_id
            .as_ref()
            .map(ToString::to_string)
            .hash(&mut hasher);
        for conversation in &chat.conversations {
            conversation.id.hash(&mut hasher);
            conversation.updated_at.hash(&mut hasher);
            chat.is_streaming(&conversation.id).hash(&mut hasher);
        }
        for window in &self.companion_dock.windows {
            window.key.hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Selects the tab's conversation when the screen opens with none.
    pub(crate) fn settle_companion_tab(&mut self, cx: &mut Context<Self>) {
        if self.companion.selected.is_some() {
            return;
        }
        let next = self.companion_tab_conversation(cx).or_else(|| {
            self.companion
                .conversations
                .iter()
                .filter(|conversation| !conversation.archived)
                .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
                .map(|conversation| conversation.id.clone())
        });
        if let Some(next) = next {
            self.show_companion_conversation(next, cx);
        }
    }

    pub(crate) fn mark_companion_seen(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(item) = self
            .companion
            .conversations
            .iter_mut()
            .find(|item| item.id == id && item.unread)
        else {
            return;
        };
        item.unread = false;
        self.write_companion(cx, {
            let id = id.to_owned();
            move |persistence| persistence.set_conversation_unread(&id, false)
        });
    }

    /// A reply arrived: without a sound, it waits where nobody looked (`R110`).
    pub(crate) fn note_companion_reply(&mut self, id: &str, cx: &mut Context<Self>) {
        let seen_in_tab = self.active_view() == AppView::Chat
            && self.companion.selected.as_deref() == Some(id)
            && !self.floating(id);
        let width = f32::MAX;
        let seen_floating = self
            .companion_dock
            .visible_windows(width)
            .iter()
            .any(|window| window.conversation_id.as_deref() == Some(id));
        if seen_in_tab || seen_floating {
            self.refresh_companion(cx);
            return;
        }
        if let Some(item) = self
            .companion
            .conversations
            .iter_mut()
            .find(|item| item.id == id)
        {
            item.unread = true;
        }
        self.write_companion(cx, {
            let id = id.to_owned();
            move |persistence| persistence.set_conversation_unread(&id, true)
        });
    }

    /// Runs a small write off the drawing thread, then reads again.
    pub(crate) fn write_companion(
        &mut self,
        cx: &mut Context<Self>,
        write: impl FnOnce(
            &ikore_core::persistence_service::PersistenceService,
        )
            -> Result<(), ikore_core::persistence_service::PersistenceServiceError>
        + Send
        + 'static,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let runtime = core.runtime_handle().clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn_blocking(move || write(core.persistence()))
                .await;
            let _ = this.update(cx, |model, cx| {
                if let Ok(Err(error)) = result {
                    model.show_companion_notice(error.to_string(), cx);
                }
                model.refresh_companion(cx);
            });
        });
        self.companion.act_tasks.retain(|_| true);
        self.companion.act_tasks.push(task);
    }

    pub(crate) fn set_companion_filter(
        &mut self,
        filter: AttachmentFilter,
        cx: &mut Context<Self>,
    ) {
        self.companion.filter = filter;
        self.companion.lay_out();
        cx.notify();
    }

    pub(crate) fn set_companion_project(
        &mut self,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.companion.project_filter = project;
        self.companion.lay_out();
        cx.notify();
    }

    pub(crate) fn toggle_companion_archive(&mut self, cx: &mut Context<Self>) {
        self.companion.show_archived = !self.companion.show_archived;
        self.companion.lay_out();
        cx.notify();
    }

    /// Pins or archives a conversation of any project.
    pub(crate) fn mark_companion(
        &mut self,
        id: String,
        mark: ConversationMark,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = self
            .companion
            .conversations
            .iter_mut()
            .find(|item| item.id == id)
        {
            match mark {
                ConversationMark::Pinned => {
                    item.pinned = on;
                    item.archived &= !on;
                }
                ConversationMark::Archived => {
                    item.archived = on;
                    item.pinned &= !on;
                }
            }
        }
        self.companion.lay_out();
        self.mark_chat_conversation(id, mark, on, cx);
        self.refresh_companion(cx);
        cx.notify();
    }

    pub(crate) fn clear_companion_search(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = self.companion.search_input.clone() {
            input.update(cx, |input, cx| input.clear(cx));
        }
        self.companion.query.clear();
        self.companion.matches = None;
        self.companion.search_task = None;
        self.companion.lay_out();
        cx.notify();
    }

    /// Esc on the tab: the search first, then the project filter.
    pub(crate) fn clear_companion_narrowing(&mut self, cx: &mut Context<Self>) -> bool {
        if self.companion.confirm_delete.take().is_some() {
            cx.notify();
            return true;
        }
        if !self.companion.query.is_empty() {
            self.clear_companion_search(cx);
            return true;
        }
        if self.companion.project_filter.is_some() {
            self.set_companion_project(None, cx);
            return true;
        }
        false
    }

    /// The search field over every message (`QC2`).
    pub(crate) fn ensure_companion_search(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<NativeTextInput> {
        if let Some(input) = &self.companion.search_input {
            return input.clone();
        }
        let input = cx.new(|cx| {
            NativeTextInput::new("Search conversations", cx)
                .compact()
                .leading_inset(px(20.0))
        });
        self.companion
            .subscriptions
            .push(cx.observe(&input, |model, input, cx| {
                let query = input.read(cx).value().to_owned();
                if query != model.companion.query {
                    model.companion.query = query;
                    model.search_companion_messages(cx);
                }
            }));
        self.companion.search_input = Some(input.clone());
        input
    }

    fn search_companion_messages(&mut self, cx: &mut Context<Self>) {
        let query = self.companion.query.trim().to_owned();
        if query.is_empty() {
            self.companion.matches = None;
            self.companion.search_task = None;
            self.companion.lay_out();
            cx.notify();
            return;
        }
        let Some(core) = self.core.clone() else {
            let needle = query.to_lowercase();
            self.companion.matches = Some(
                self.companion
                    .conversations
                    .iter()
                    .filter(|item| item.title.to_lowercase().contains(&needle))
                    .map(|item| MessageMatch {
                        conversation_id: item.id.clone(),
                        message_id: None,
                        title: item.title.clone(),
                        excerpt: None,
                        project_name: item.project_name.clone(),
                        updated_at: item.updated_at.clone(),
                    })
                    .collect(),
            );
            self.companion.lay_out();
            cx.notify();
            return;
        };
        let runtime = core.runtime_handle().clone();
        self.companion.search_task = Some(cx.spawn(async move |this, cx| {
            // Typing fast asks once, for what was written last.
            cx.background_executor()
                .timer(Duration::from_millis(160))
                .await;
            let sought = query.clone();
            let found = runtime
                .spawn_blocking(move || core.persistence().search_companion(&sought))
                .await;
            let _ = this.update(cx, |model, cx| {
                if model.companion.query.trim() != query {
                    return;
                }
                if let Ok(Ok(found)) = found {
                    model.companion.matches = Some(found);
                    model.companion.lay_out();
                    cx.notify();
                }
            });
        }));
    }

    /// Opens a search result on the message it found, which glows (`QC2`).
    pub(crate) fn open_companion_match(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(found) = self
            .companion
            .matches
            .as_ref()
            .and_then(|matches| matches.get(index))
            .cloned()
        else {
            return;
        };
        self.companion.seek.replace(found.message_id.clone());
        self.companion.highlight = found.message_id.map(|message| (message, Instant::now()));
        self.chat.update(cx, |chat, _| {
            chat.history_expanded = Some(found.conversation_id.clone().into())
        });
        self.show_companion_conversation(found.conversation_id, cx);
    }

    /// "Take with me" and "Bring to the tab" move one conversation between the surfaces.
    pub(crate) fn take_companion_with_me(&mut self, id: String, cx: &mut Context<Self>) {
        self.persist_companion_immediately(cx);
        // Only a conversation the column shows has somewhere to leave from.
        if self.active_view() == AppView::Chat && self.companion.selected.as_deref() == Some(&id) {
            self.start_companion_flight(&id, true, crate::companion_flight::INTO_FLOAT, cx);
        }
        self.open_companion_chat(id, cx);
    }

    pub(crate) fn bring_companion_to_tab(&mut self, id: String, cx: &mut Context<Self>) {
        self.expand_companion_chat(id, cx);
    }

    /// Deletes a conversation after a second click.
    pub(crate) fn delete_companion_conversation(&mut self, id: String, cx: &mut Context<Self>) {
        if self.companion.confirm_delete.as_deref() != Some(&id) {
            self.companion.confirm_delete = Some(id);
            cx.notify();
            return;
        }
        self.companion.confirm_delete = None;
        let keys = self
            .companion_dock
            .windows
            .iter()
            .filter(|window| window.conversation_id.as_deref() == Some(id.as_str()))
            .map(|window| window.key.clone())
            .collect::<Vec<_>>();
        for key in keys {
            self.companion_dock.close(&key);
        }
        if self.companion.selected.as_deref() == Some(&id) {
            self.companion.selected = None;
        }
        self.companion.conversations.retain(|item| item.id != id);
        self.companion.lay_out();
        // The chat's own confirmation was this one.
        self.chat.update(cx, |chat, _| {
            chat.pending_delete_conversation_id = Some(id.clone().into())
        });
        self.delete_chat_conversation(id, cx);
        cx.notify();
    }

    /// Goes to the place a reply was read from. From the tab the conversation comes along,
    /// floating (`R109`); in another project the app switches to it first.
    pub(crate) fn open_companion_evidence(
        &mut self,
        kind: EvidenceKind,
        project: String,
        subject: String,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_view() == AppView::Chat
            && let Some(id) = self.companion.selected.clone()
            && !self.floating(&id)
        {
            self.start_companion_flight(
                &id,
                true,
                crate::companion_flight::INTO_FLOAT_FROM_EVIDENCE,
                cx,
            );
            self.open_companion_chat(id, cx);
        }
        let run = self
            .projects_sidebar
            .projects
            .iter()
            .flat_map(|entry| &entry.sessions)
            .find(|session| session.id == subject)
            .map(|session| session.kind);
        let here = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(AsRef::as_ref)
            == Some(project.as_str());
        match kind {
            EvidenceKind::Pulsation => self.open_sidebar_session(
                &project,
                run.unwrap_or(SessionKind::Pipeline),
                subject,
                Some(window),
                cx,
            ),
            EvidenceKind::Logs => {
                if !here && !self.switch_to_project(&project, cx) {
                    return;
                }
                self.select_view(AppView::Logs, cx);
            }
            EvidenceKind::Pipeline => {
                if !here && !self.switch_to_project(&project, cx) {
                    return;
                }
                self.select_view(AppView::Agents, cx);
                self.open_pipeline_in_v4(subject, None, cx);
            }
            EvidenceKind::File => {
                if here {
                    self.open_workspace_file(subject, cx);
                } else if self.switch_to_project(&project, cx) {
                    self.companion.pending_file = Some((project, subject));
                    self.select_view(AppView::Workspace, cx);
                }
            }
        }
        cx.notify();
    }

    fn switch_to_project(&mut self, project: &str, cx: &mut Context<Self>) -> bool {
        let Some(path) = self
            .projects_sidebar
            .projects
            .iter()
            .find(|entry| entry.project.id == project)
            .map(|entry| entry.project.workspace_path.clone())
        else {
            self.show_companion_notice("That project is no longer in the list.".into(), cx);
            return false;
        };
        self.switch_project_preserving_place(project, path, cx);
        true
    }

    /// Opens the file an evidence pointed at once its project is the open one.
    pub(crate) fn open_pending_companion_file(&mut self, cx: &mut Context<Self>) {
        let open = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string);
        if let Some((_, path)) = self
            .companion
            .pending_file
            .take_if(|(project, _)| Some(project.as_str()) == open.as_deref())
        {
            self.open_workspace_file(path, cx);
        }
    }

    /// The answered entry says so in every conversation that shows it (`N129`).
    pub(crate) fn note_need_answered(&mut self, need: &str, cx: &mut Context<Self>) {
        let at = Utc::now().to_rfc3339();
        for conversation in &mut self.companion.conversations {
            for attachment in &mut conversation.attachments {
                if attachment.need_id.as_deref() == Some(need) && attachment.resolved_at.is_none() {
                    attachment.resolved_at = Some(at.clone());
                }
            }
        }
        let need = need.to_owned();
        self.write_companion(cx, move |persistence| {
            persistence.resolve_companion_shortcut(&need, &at)
        });
    }

    /// The target a new conversation starts on: the Companion's own (`N136`), or the panel's.
    pub(crate) fn companion_new_target(
        &self,
        cx: &gpui::App,
    ) -> Option<ChatExecutionTargetRequest> {
        self.companion
            .settings
            .model
            .clone()
            .or_else(|| self.chat.read(cx).panel_target())
    }

    /// "Ask Companion" about something that waits: today's conversation about the same run or
    /// agent goes on; otherwise a new one is born with it attached (`N134`, `N242`, `R108`).
    pub(crate) fn ask_companion_with(
        &mut self,
        item: NeedsYouItem,
        cx: &mut Context<Self>,
    ) -> bool {
        let attachment = attachment_of_need(&item);
        // A decision of the open project keeps its own card, with all of its actions.
        let decision = match &item.need {
            Need::Decision(decision)
                if decision.kind != PendingDecisionKind::BaseReview
                    && self.companion_dock.project_id.as_deref()
                        == Some(item.project_id.as_str()) =>
            {
                Some(decision.id.clone())
            }
            _ => None,
        };
        self.ask_companion_about(attachment, item.agent, decision, cx)
    }

    /// Today's conversation about `attachment` or its agent, or a new one with it attached,
    /// opened in the floating chat (or kept in the tab, when that is where it already is).
    pub(crate) fn ask_companion_about(
        &mut self,
        attachment: Attachment,
        agent: Option<String>,
        decision: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(core) = self.core.clone() else {
            return false;
        };
        let Some(target) = self.companion_new_target(cx) else {
            return false;
        };
        let runtime = core.runtime_handle().clone();
        let task = cx.spawn(async move |this, cx| {
            let attached = attachment.clone();
            let since = start_of_today();
            let topic = decision.clone();
            let asked = runtime
                .spawn_blocking(move || -> Result<String, String> {
                    let persistence = core.persistence();
                    let mut subjects = vec![attached.subject_id.as_str()];
                    if let Some(agent) = &agent {
                        subjects.push(agent);
                    }
                    let found = persistence
                        .todays_conversation_about(&subjects, since)
                        .map_err(|error| error.to_string())?;
                    let conversation = match (found, &decision) {
                        (Some(found), _) => found,
                        (None, Some(decision)) => persistence
                            .ensure_decision_conversation(&attached.project_id, decision)
                            .map_err(|error| error.to_string())?,
                        (None, None) => core
                            .chat()
                            .create_companion_conversation(
                                &attached.project_id,
                                target,
                                agent.as_deref(),
                            )
                            .map_err(|error| error.message)?,
                    };
                    persistence
                        .attach_to_conversation(&conversation, &attached)
                        .map_err(|error| error.to_string())?;
                    Ok(conversation)
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|asked| asked);
            let _ = this.update(cx, |model, cx| {
                match asked {
                    Ok(conversation) => {
                        // Already on the tab: it receives the attachment there.
                        let on_tab = model.active_view() == AppView::Chat
                            && model.companion.selected.as_deref() == Some(conversation.as_str())
                            && !model.floating(&conversation);
                        if on_tab {
                            model.show_companion_conversation(conversation, cx);
                        } else if let Some(decision) = topic {
                            model.open_companion_decision_with(decision, conversation, cx);
                        } else {
                            model.open_companion_chat(conversation, cx);
                        }
                        model.refresh_companion(cx);
                    }
                    Err(error) => model.show_companion_notice(error, cx),
                }
                cx.notify();
            });
        });
        self.companion.act_tasks.push(task);
        true
    }

    /// A new conversation from the tab's button.
    pub(crate) fn new_companion_conversation(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.companion_new_target(cx) else {
            self.show_companion_notice(
                "Choose the Companion's model in Settings, then start a conversation.".into(),
                cx,
            );
            return;
        };
        let readable = |model: &Self, id: &str| {
            !model
                .companion
                .projects
                .iter()
                .any(|project| project.id == id && project.excluded)
        };
        let current = self
            .chat
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
            .filter(|id| readable(self, id));
        let project = self
            .companion
            .project_filter
            .clone()
            .or(current)
            .or_else(|| {
                self.companion
                    .projects
                    .iter()
                    .find(|project| !project.excluded)
                    .map(|project| project.id.clone())
            });
        let (Some(core), Some(project)) = (self.core.clone(), project) else {
            self.create_chat_conversation(cx);
            return;
        };
        let runtime = core.runtime_handle().clone();
        let task = cx.spawn(async move |this, cx| {
            let created = runtime
                .spawn_blocking(move || {
                    core.chat()
                        .create_companion_conversation(&project, target, None)
                        .map_err(|error| error.message)
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|created| created);
            let _ = this.update(cx, |model, cx| {
                match created {
                    Ok(id) => {
                        model.companion.project_filter = None;
                        model.show_companion_conversation(id, cx);
                    }
                    Err(error) => model.show_companion_notice(error, cx),
                }
                cx.notify();
            });
        });
        self.companion.act_tasks.push(task);
    }

    fn save_companion_choices(&mut self, settings: CompanionSettings, cx: &mut Context<Self>) {
        self.companion.settings = settings.clone();
        for project in &mut self.companion.projects {
            project.excluded = settings.excluded_projects.contains(&project.id);
        }
        self.write_companion(cx, move |persistence| {
            persistence.save_companion_settings(&settings)
        });
        cx.notify();
    }

    /// Takes a project out of what the Companion reads, or puts it back (`N141`).
    pub(crate) fn set_companion_excluded(
        &mut self,
        project: String,
        excluded: bool,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.companion.settings.clone();
        settings.excluded_projects.retain(|id| id != &project);
        if excluded {
            settings.excluded_projects.push(project);
        }
        self.save_companion_choices(settings, cx);
    }

    pub(crate) fn set_companion_model_choice(
        &mut self,
        fallback: bool,
        target: Option<ChatExecutionTargetRequest>,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.companion.settings.clone();
        if fallback {
            settings.fallback = target;
        } else {
            settings.model = target;
        }
        self.save_companion_choices(settings, cx);
    }

    /// The developer saw, once, that what the Companion reads goes to its provider (`N135`).
    pub(crate) fn accept_companion_disclosure(&mut self, cx: &mut Context<Self>) {
        let mut settings = self.companion.settings.clone();
        settings.disclosed = true;
        self.save_companion_choices(settings, cx);
    }

    /// What the composer says when this conversation's account is over its quota and the
    /// reserve answers, or there is none (`QC8`, `I50`).
    pub(crate) fn companion_reserve_note(&self, id: &str, cx: &gpui::App) -> Option<String> {
        let chat = self.chat.read(cx);
        let record = chat.record(id)?;
        let backend = record.cli_backend?;
        let quota = self.quota.backend(backend)?;
        let window = quota.tightest(Utc::now())?;
        let limit = self.core.as_ref().map_or(90, |core| {
            core.persistence().host().limits().quota_limit_percent
        });
        if window.used_percent < f64::from(limit) {
            return None;
        }
        Some(match &self.companion.settings.fallback {
            Some(target) => format!(
                "Using the reserve: {}",
                crate::chat_view::target_request_line(chat, target)
            ),
            None => format!("{} quota is over", backend.label()),
        })
    }

    /// Three questions of the moment, for a tab with no conversation (`R112`).
    pub(crate) fn questions_of_the_moment(&self) -> [String; 3] {
        let stopped = self
            .needs_you
            .waiting()
            .find(|item| matches!(item.need, Need::Quota(_) | Need::LoopExhausted { .. }))
            .and_then(|item| item.agent.clone());
        [
            "What is running now?".into(),
            stopped.map_or_else(
                || "What needs me right now?".into(),
                |agent| format!("Why did {agent} stop?"),
            ),
            "What changed since yesterday?".into(),
        ]
    }

    /// Starts a conversation with one of those questions and sends it.
    pub(crate) fn ask_question_of_the_moment(&mut self, question: String, cx: &mut Context<Self>) {
        self.companion.pending_question = Some(question);
        self.create_chat_conversation(cx);
    }

    /// The tab's new conversation arrived: it is shown, with its question of the moment.
    pub(crate) fn companion_tab_created(
        &mut self,
        created: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let question = self.companion.pending_question.take();
        let Some(id) = created else {
            return;
        };
        self.companion.selected = Some(id.clone());
        self.keep_companion_conversations(cx);
        if let Some(question) = question {
            let input = self.ensure_chat_composer(&id, cx);
            // Nothing leaves before the developer saw, once, where it goes (`N135`).
            if self.companion.settings.disclosed {
                self.send_chat_message_to(id.clone(), question, cx);
            } else {
                input.update(cx, |input, cx| input.set_value(question, cx));
            }
        }
        self.refresh_companion(cx);
    }
}

#[cfg(test)]
#[path = "companion_hub_tests.rs"]
mod tests;
