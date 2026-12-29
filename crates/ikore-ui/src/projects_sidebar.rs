//! The projects sidebar: every project, its branches and its runs (`UF2`, `N165`, `N236`).
//!
//! What asks for the developer comes first, then failures, then what runs. The order waits
//! three seconds before it changes and never changes under the pointer.

use crate::appearance::geometry::{Side, Surface};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, FocusHandle, IntoElement, Pixels, SharedString, Subscription, Task,
    Window, div, prelude::*, px,
};
use ikore_core::persistence_service::{
    ProjectSessions, SessionEntry, SessionKind, SessionState, SessionStatus,
};

use crate::app_model::{AppModel, AppView};
use crate::icons::Icon;
use crate::shell_commands::UiCommand;
use crate::theme;
use crate::widgets::{StateMark, state_mark};

pub(crate) const PROJECTS_SIDEBAR_WIDTH: Pixels = px(262.0);
/// Window width under which the sidebar stays closed so the centre view keeps its minimum width.
pub(crate) const PROJECTS_SIDEBAR_MIN_WINDOW: Pixels = px(1000.0);
/// Sessions of each kind listed under a project.
const SESSIONS_PER_KIND: usize = 8;
/// Runs shown under a branch before "+2 runs".
const RUNS_SHOWN: usize = 4;
/// Branches listed besides the current one.
const OTHER_BRANCHES: usize = 4;
/// Reorder debounce window (`UF2`, `N165`): never jump items under the user's cursor.
pub(crate) const REORDER_DEBOUNCE: Duration = Duration::from_secs(3);

/// Strict execution priority ordering in the v4 sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ExecutionPriority {
    NeedsYou = 0,
    Failed = 1,
    Running = 2,
    WaitingQuota = 3,
    Unconfirmed = 4,
    Queued = 5,
    Cancelled = 6,
    Completed = 7,
}

impl ExecutionPriority {
    pub(crate) fn from_session(session: &SessionEntry) -> Self {
        match session.status {
            SessionStatus::NeedsYou => Self::NeedsYou,
            SessionStatus::Failed => Self::Failed,
            SessionStatus::Running => Self::Running,
            SessionStatus::WaitingQuota => Self::WaitingQuota,
            SessionStatus::Unconfirmed => Self::Unconfirmed,
            SessionStatus::Queued | SessionStatus::Idle => Self::Queued,
            SessionStatus::Cancelled => Self::Cancelled,
            SessionStatus::Completed => Self::Completed,
        }
    }

    pub(crate) fn mark(self) -> StateMark {
        match self {
            Self::NeedsYou => StateMark::NeedsYou,
            Self::Failed => StateMark::Failed,
            Self::Running => StateMark::Running,
            Self::WaitingQuota => StateMark::WaitingQuota,
            Self::Unconfirmed => StateMark::Unconfirmed,
            Self::Queued => StateMark::Queued,
            Self::Cancelled => StateMark::Cancelled,
            Self::Completed => StateMark::Done,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs you",
            Self::Failed => "failed",
            Self::Running => "running",
            Self::WaitingQuota => "waiting for quota",
            Self::Unconfirmed => "not confirmed",
            Self::Queued => "queued",
            Self::Cancelled => "cancelled",
            Self::Completed => "done",
        }
    }
}

/// A branch of the open project and the runs that belong to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SidebarBranchEntry {
    pub(crate) name: String,
    pub(crate) active: bool,
    /// What is different there, in a few words.
    pub(crate) note: Option<String>,
    pub(crate) execution_ids: Vec<String>,
}

/// Pure, deterministic reorder guard implementing `UF2` / `N165`:
/// - Holds reordering for `3 s` (`REORDER_DEBOUNCE`) after a priority change arrives.
/// - Freezes reordering completely while the pointer hovers the sidebar.
/// - Appends brand-new IDs at the end until the debounce settles so existing rows never jump.
#[derive(Default)]
pub(crate) struct SidebarOrderGuard {
    committed: HashMap<String, Vec<String>>,
    pending: HashMap<String, (Vec<String>, Instant)>,
    pub(crate) hovered: bool,
}

impl SidebarOrderGuard {
    /// Returns the display order for `scope_key`, updating pending/committed state at `now`.
    pub(crate) fn resolve(
        &mut self,
        scope_key: &str,
        proposed: Vec<String>,
        now: Instant,
    ) -> Vec<String> {
        let Some(existing) = self.committed.get(scope_key).cloned() else {
            self.committed
                .insert(scope_key.to_string(), proposed.clone());
            self.pending.remove(scope_key);
            return proposed;
        };

        if existing == proposed {
            self.pending.remove(scope_key);
            return existing;
        }

        if self.hovered {
            // Freeze committed order while pointer rests on the sidebar; keep pending refreshed
            // so the 3-second countdown restarts cleanly once the pointer leaves.
            self.pending
                .insert(scope_key.to_string(), (proposed.clone(), now));
            return Self::merge_without_jumping(&existing, &proposed);
        }

        if let Some((pending_ids, since)) = self.pending.get(scope_key) {
            if *pending_ids == proposed && now.saturating_duration_since(*since) >= REORDER_DEBOUNCE
            {
                self.committed
                    .insert(scope_key.to_string(), proposed.clone());
                self.pending.remove(scope_key);
                return proposed;
            }
            if *pending_ids != proposed {
                self.pending
                    .insert(scope_key.to_string(), (proposed.clone(), now));
            }
        } else {
            self.pending
                .insert(scope_key.to_string(), (proposed.clone(), now));
        }

        Self::merge_without_jumping(&existing, &proposed)
    }

    /// Commits any pending order whose 3 s debounce has elapsed (called on ticks / unhover).
    pub(crate) fn flush_due(&mut self, now: Instant) -> bool {
        if self.hovered {
            return false;
        }
        let due: Vec<(String, Vec<String>)> = self
            .pending
            .iter()
            .filter(|(_, (_, since))| now.saturating_duration_since(*since) >= REORDER_DEBOUNCE)
            .map(|(k, (ids, _))| (k.clone(), ids.clone()))
            .collect();
        let changed = !due.is_empty();
        for (k, ids) in due {
            self.committed.insert(k.clone(), ids);
            self.pending.remove(&k);
        }
        changed
    }

    pub(crate) fn set_hovered(&mut self, hovered: bool, now: Instant) {
        if self.hovered == hovered {
            return;
        }
        self.hovered = hovered;
        if !hovered {
            // Reset pending timestamps when leaving so the full 3 s window runs after unhover.
            for (_, since) in self.pending.values_mut() {
                *since = now;
            }
        }
    }

    /// Keeps still-present IDs in their previous positions and appends genuinely new IDs at the
    /// bottom so nothing shifts above or under the cursor during the freeze/debounce window.
    fn merge_without_jumping(existing: &[String], proposed: &[String]) -> Vec<String> {
        let proposed_set: HashSet<&str> = proposed.iter().map(String::as_str).collect();
        let mut merged: Vec<String> = existing
            .iter()
            .filter(|id| proposed_set.contains(id.as_str()))
            .cloned()
            .collect();
        let existing_set: HashSet<String> = merged.iter().cloned().collect();
        for id in proposed {
            if !existing_set.contains(id) {
                merged.push(id.clone());
            }
        }
        merged
    }
}

#[derive(Default)]
pub(crate) struct ProjectsSidebar {
    pub(crate) open: bool,
    pub(crate) projects: Vec<ProjectSessions>,
    /// The branches of a project, the current one first. Only the open project reads its own.
    pub(crate) branches_by_project: HashMap<String, Vec<SidebarBranchEntry>>,
    /// The branch names of the open project as Git last gave them.
    branch_names: Option<BranchNames>,
    pub(crate) error: Option<SharedString>,
    /// Projects the developer folded or unfolded by hand. The open project and the ones where
    /// something runs or waits start unfolded.
    toggled: HashSet<String>,
    /// Folded branch keys (`"{project_id}:{branch}"`).
    folded_branches: HashSet<String>,
    /// Branches showing all their runs, by the same key.
    expanded_branches: HashSet<String>,
    /// 3 s reorder debounce & hover freeze guard (`UF2`, `N165`).
    pub(crate) order_guard: SidebarOrderGuard,
    /// Tracks whether the user manually toggled the sidebar so view defaults don't fight them.
    pub(crate) user_toggled: bool,
    /// Pending session click carried across an asynchronous project switch.
    pending_session: Option<(String, SessionKind, String)>,
    /// The project whose implementation starts as soon as it is open.
    pending_start: Option<String>,
    debounce_task: Option<Task<()>>,
    loading: bool,
    task: Option<Task<()>>,
    focus: Option<SidebarFocus>,
}

/// Asking Git costs a few processes, so the names are read now and then, not on every poll.
#[derive(Clone)]
struct BranchNames {
    project_id: String,
    current: String,
    local: Vec<String>,
    read_at: std::time::Instant,
}

const BRANCHES_FOR: std::time::Duration = std::time::Duration::from_secs(20);

/// Where the focus of the sidebar lives, and where it goes when the sidebar loses it.
struct SidebarFocus {
    panel: FocusHandle,
    /// The rail button that opens the sidebar.
    trigger: FocusHandle,
    /// The focus was inside the sidebar when the shell was last drawn.
    owned: bool,
    _lost: Subscription,
}

impl ProjectsSidebar {
    /// Nothing of the reading on its way comes back.
    pub(crate) fn stop_reading(&mut self) {
        self.task = None;
        self.loading = false;
    }

    #[cfg(test)]
    pub(crate) fn is_reading(&self) -> bool {
        self.task.is_some()
    }

    pub(crate) fn unfolded(&self, entry: &ProjectSessions, open_project: bool) -> bool {
        let live = matches!(entry.state, SessionState::Waiting | SessionState::Running);
        (open_project || live) != self.toggled.contains(&entry.project.id)
    }

    pub(crate) fn branch_unfolded(&self, project_id: &str, branch: &str) -> bool {
        !self
            .folded_branches
            .contains(&format!("{project_id}:{branch}"))
    }

    /// Whether the sidebar should default open on `view` per the v4 shell layout (`4A` §2.3):
    /// closed on Home, Forge, Learning, Companion, Notes, and Workspace; open on operational views.
    pub(crate) fn default_open_for_view(view: AppView) -> bool {
        matches!(
            view,
            AppView::Pulsations
                | AppView::Vault
                | AppView::Agents
                | AppView::Logs
                | AppView::Canvas
        )
    }

    pub(crate) fn owns_focus(&self, handle: &FocusHandle) -> bool {
        self.focus
            .as_ref()
            .is_some_and(|f| &f.panel == handle || &f.trigger == handle)
    }
}

/// The current branch and a few others, each with the runs that started on it. A run that does
/// not say its branch belongs to the current one.
fn branch_entries(
    current: &str,
    local: &[String],
    sessions: &[SessionEntry],
) -> Vec<SidebarBranchEntry> {
    let others: Vec<&String> = local
        .iter()
        .filter(|name| name.as_str() != current)
        .take(OTHER_BRANCHES)
        .collect();
    let elsewhere = |session: &SessionEntry| {
        let branch = session.run.as_ref()?.branch.as_ref()?;
        others.iter().find(|name| **name == branch).copied()
    };
    let runs_on = |branch: Option<&String>| {
        sessions
            .iter()
            .filter(|session| session.run.is_some() && elsewhere(session) == branch)
            .map(|session| session.id.clone())
            .collect()
    };
    let mut entries = vec![SidebarBranchEntry {
        name: current.to_owned(),
        active: true,
        note: None,
        execution_ids: runs_on(None),
    }];
    for name in &others {
        entries.push(SidebarBranchEntry {
            name: (*name).clone(),
            active: false,
            note: None,
            execution_ids: runs_on(Some(name)),
        });
    }
    entries
}

/// The sidebar is open and the window has room for it.
pub(crate) fn sidebar_shown(model: &AppModel, window: &Window) -> bool {
    model.projects_sidebar.open && window.viewport_size().width >= PROJECTS_SIDEBAR_MIN_WINDOW
}

fn kind_label(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Pulsation => "Implementation run",
        SessionKind::Pipeline => "Pipeline run",
        SessionKind::Feature => "Feature",
        SessionKind::Conversation => "Conversation",
    }
}

/// Compact time of a session: how long it runs, or how long ago it ended.
pub(crate) fn session_time(session: &SessionEntry, priority: ExecutionPriority) -> Option<String> {
    let run = session.run.as_ref()?;
    match priority {
        ExecutionPriority::Completed | ExecutionPriority::Cancelled | ExecutionPriority::Failed => {
            let ended = run.finished_at.as_deref().unwrap_or(&session.updated_at);
            Some(match crate::time::elapsed_since(ended)?.as_str() {
                "now" => "just now".to_owned(),
                elapsed => format!("{elapsed} ago"),
            })
        }
        _ => crate::time::elapsed_since(&run.started_at),
    }
}

/// The second line of a run: who has the turn, or how it ended.
fn session_turn(session: &SessionEntry, priority: ExecutionPriority) -> (String, String) {
    let Some(run) = &session.run else {
        return (session.detail.clone(), String::new());
    };
    let role = |agent: &ikore_core::persistence_service::SessionAgent| {
        crate::pipelines_v4::blocks::readable_id(&agent.id)
    };
    let mut models: Vec<&str> = Vec::new();
    for model in run.agents.iter().filter_map(|agent| agent.model.as_deref()) {
        if !models.contains(&model) {
            models.push(model);
        }
    }
    // One chip per row: the names of the agents need the room more than a second model does.
    let models = match models.as_slice() {
        [] => String::new(),
        [only] => only.trim_start_matches("claude-").to_owned(),
        [first, rest @ ..] => {
            format!("{} +{}", first.trim_start_matches("claude-"), rest.len())
        }
    };
    let who = match run.agents.as_slice() {
        [] => priority.label().to_owned(),
        [first, ..] => {
            let names: Vec<&str> = run
                .agents
                .iter()
                .filter_map(|agent| agent.name.as_deref())
                .collect();
            if names.is_empty() {
                role(first)
            } else {
                format!("{} · {}", names.join(" + "), role(first))
            }
        }
    };
    let who = match (priority, run.waiting_until.as_deref()) {
        (ExecutionPriority::WaitingQuota, Some(until)) => match crate::time::clock_label(until) {
            Some(time) => format!("back at {time} · {who}"),
            None => who,
        },
        _ => who,
    };
    (who, models)
}

/// What resting on a session says: its kind, where it stands and when it last changed.
fn session_summary(
    session: &SessionEntry,
    priority: ExecutionPriority,
    open_project: bool,
) -> String {
    let mut summary = format!(
        "{} · {} · {}",
        session.title,
        kind_label(session.kind),
        priority.label()
    );
    if let Some(time) = session_time(session, priority) {
        summary.push_str(" · ");
        summary.push_str(&time);
    }
    if !open_project {
        summary.push_str(". Opens its project.");
    }
    summary
}

/// Sorts sessions strictly by [`ExecutionPriority`] (`NeedsYou` > `Failed` > `Running` >
/// `WaitingQuota` > `Unconfirmed` > `Queued` > `Cancelled` > `Completed`), preserving order on ties.
pub(crate) fn sort_sessions_by_priority(sessions: &[SessionEntry]) -> Vec<&SessionEntry> {
    let mut sorted: Vec<&SessionEntry> = sessions.iter().collect();
    sorted.sort_by_key(|session| ExecutionPriority::from_session(session));
    sorted
}

/// The sidebar element, or `None` while it is closed or the window is too narrow for it.
pub(crate) fn projects_sidebar(
    model: &mut AppModel,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    if !sidebar_shown(model, window) {
        return None;
    }
    let now = Instant::now();
    let open_project = model.workspace.read(cx).project_id.clone();
    let active_branch = model
        .active_branch_name(cx)
        .unwrap_or_else(|| "main".into());
    let inspected_branch = model.inspected_branch.clone();
    let shown_run = crate::pipelines_v4::run_panel::shown_run(model, cx)
        .and_then(|shown| shown.run.map(|run| run.execution_id.clone()));
    let selected = [
        model
            .pulsations
            .read(cx)
            .active_pulsation_id
            .as_ref()
            .map(ToString::to_string),
        shown_run,
        model.forge_v4.feature.clone(),
        model
            .chat
            .read(cx)
            .active_conversation
            .as_ref()
            .map(ToString::to_string),
    ];
    let sky = (model.active_view() == AppView::Vault).then(|| {
        let reading = model.observatory_v4.reading.as_ref();
        reading.map(|reading| reading.reader.clone())
    });
    let is_selected = |session: &SessionEntry| {
        let selected = match session.kind {
            SessionKind::Pulsation | SessionKind::Pipeline if sky.is_some() => {
                return sky.as_ref().and_then(Option::as_ref) == Some(&session.id);
            }
            SessionKind::Pulsation => &selected[0],
            SessionKind::Pipeline => &selected[1],
            SessionKind::Feature => &selected[2],
            SessionKind::Conversation => &selected[3],
        };
        selected.as_deref() == Some(session.id.as_str())
    };

    // Snapshot projects and resolve debounced display order without borrowing `model` twice.
    let projects = model.projects_sidebar.projects.clone();
    let loading = model.projects_sidebar.loading;
    let error = model.projects_sidebar.error.clone();
    let focus_handle = model
        .projects_sidebar
        .focus
        .as_ref()
        .map(|f| f.panel.clone());
    let branches_map = model.projects_sidebar.branches_by_project.clone();
    // The Observatory compares the notes of a branch, not its pipelines (`N187`).
    let on_sky = model.active_view() == AppView::Vault;

    let mut ordered_by_scope: HashMap<String, Vec<String>> = HashMap::new();
    for entry in &projects {
        let sorted = sort_sessions_by_priority(&entry.sessions);
        let proposed: Vec<String> = sorted.iter().map(|s| s.id.clone()).collect();
        let resolved = model
            .projects_sidebar
            .order_guard
            .resolve(&entry.project.id, proposed, now);
        ordered_by_scope.insert(entry.project.id.clone(), resolved);
    }
    if !model.projects_sidebar.order_guard.hovered
        && !model.projects_sidebar.order_guard.pending.is_empty()
    {
        model.schedule_projects_sidebar_debounce_wakeup(cx);
    }

    let mut list = div()
        .id("projects-sidebar-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .on_hover(cx.listener(|model, hovered, _, cx| {
            model.set_projects_sidebar_hovered(*hovered, cx);
        }));

    if projects.is_empty() {
        list = list.child(
            div()
                .px(px(12.0))
                .py(px(6.0))
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child(if loading {
                    "Reading projects…"
                } else {
                    "No project yet. Open a workspace to start one."
                }),
        );
    }

    for (index, entry) in projects.iter().enumerate() {
        let project_id = entry.project.id.as_str();
        let is_open = open_project.as_ref().map(AsRef::as_ref) == Some(project_id);
        let unfolded = model.projects_sidebar.unfolded(entry, is_open);
        let mut block = div()
            .flex_shrink_0()
            .py(px(6.0))
            .when(index > 0, |block| block.divider(Side::Top))
            .flex()
            .flex_col()
            .child(project_row(
                entry,
                is_open,
                unfolded,
                model.sky_words_of_list(project_id, None),
                cx,
            ));
        if unfolded {
            let ordered = ordered_by_scope
                .get(project_id)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let by_id: HashMap<&str, &SessionEntry> =
                entry.sessions.iter().map(|s| (s.id.as_str(), s)).collect();
            let sessions = |runs: bool| {
                ordered
                    .iter()
                    .filter_map(|id| by_id.get(id.as_str()).copied())
                    .filter(|session| session.run.is_some() == runs)
                    .collect::<Vec<_>>()
            };
            let runs = sessions(true);
            let others = sessions(false);
            // Only the open project knows its branch; the runs of the others stand alone.
            let known = branches_map.get(project_id).cloned();
            let named = is_open || known.is_some();
            let branches = known.unwrap_or_else(|| {
                vec![SidebarBranchEntry {
                    name: active_branch.clone(),
                    active: true,
                    note: None,
                    execution_ids: runs.iter().map(|run| run.id.clone()).collect(),
                }]
            });
            for branch in &branches {
                let branch_open = !named
                    || model
                        .projects_sidebar
                        .branch_unfolded(project_id, &branch.name);
                let inspected =
                    is_open && inspected_branch.as_deref() == Some(branch.name.as_str());
                if named {
                    let note = if on_sky {
                        model.sky_words_of_list(project_id, Some(&branch.name))
                    } else {
                        branch.note.clone()
                    };
                    block = block.child(branch_row(
                        project_id,
                        branch,
                        note,
                        is_open,
                        branch_open,
                        inspected,
                        cx,
                    ));
                }
                if !branch_open {
                    continue;
                }
                let on_branch: Vec<&SessionEntry> = runs
                    .iter()
                    .copied()
                    .filter(|run| branch.execution_ids.contains(&run.id))
                    .collect();
                if on_branch.is_empty() && branch.active {
                    block = block.child(quiet_line("No run yet"));
                }
                let key = format!("{project_id}:{}", branch.name);
                let all = model.projects_sidebar.expanded_branches.contains(&key);
                let visible = if all { on_branch.len() } else { RUNS_SHOWN };
                for run in on_branch.iter().take(visible) {
                    let selected = is_open && inspected_branch.is_none() && is_selected(run);
                    block = block.child(run_row(entry, run, is_open, selected, cx));
                }
                if on_branch.len() > RUNS_SHOWN {
                    block = block.child(more_runs(key, on_branch.len() - RUNS_SHOWN, all, cx));
                }
            }
            for session in others {
                let selected = is_open && is_selected(session);
                block = block.child(session_row(entry, session, is_open, selected, cx));
            }
        }
        list = list.child(block);
    }

    Some(
        div()
            .debug_selector(|| "projects-sidebar".into())
            .when_some(focus_handle, |panel, focus| panel.track_focus(&focus))
            .w(PROJECTS_SIDEBAR_WIDTH)
            .flex_shrink_0()
            .min_h_0()
            .pb_2()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .h(px(34.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .text_color(theme::text_muted())
                    .child("Projects and runs")
                    .child(crate::widgets::info_tip(
                        "projects-sidebar",
                        "What asks for you comes first, then failures and what is running. The list waits 3 seconds before it moves, and it never moves under your pointer. Click another branch to look at its pipelines without leaving yours.",
                    )),
            )
            .when_some(error, |panel, error| {
                panel.child(
                    div()
                        .px(px(12.0))
                        .pb(px(6.0))
                        .text_size(px(12.0))
                        .text_color(theme::danger())
                        .child(error),
                )
            })
            .child(crate::steady::steady(
                "projects-sidebar-steady",
                "projects",
                list,
            ))
            .into_any_element(),
    )
}

fn quiet_line(text: &'static str) -> AnyElement {
    div()
        .pl(px(34.0))
        .py(px(4.0))
        .text_size(px(12.0))
        .text_color(theme::text_subtle())
        .child(text)
        .into_any_element()
}

fn more_runs(key: String, hidden: usize, all: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let selector = format!("sidebar-more:{key}");
    let text = match (all, hidden) {
        (true, _) => "Show fewer".to_owned(),
        (false, 1) => "+1 run".to_owned(),
        (false, hidden) => format!("+{hidden} runs"),
    };
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .ml(px(28.0))
        .mr(px(8.0))
        .px(px(30.0 - 24.0))
        .py(px(3.0))
        .rounded(px(6.0))
        .row_corners()
        .text_size(px(12.0))
        .text_color(theme::text_subtle())
        .cursor_pointer()
        .hover(|style| style.text_color(theme::text()))
        .focus_row(theme::chosen_on_canvas())
        .on_click(cx.listener(move |model, _, _, cx| {
            let expanded = &mut model.projects_sidebar.expanded_branches;
            if !expanded.remove(&key) {
                expanded.insert(key.clone());
            }
            cx.notify();
        }))
        .child(text)
        .into_any_element()
}

fn branch_row(
    project_id: &str,
    branch: &SidebarBranchEntry,
    note: Option<String>,
    is_open_project: bool,
    unfolded: bool,
    is_inspected_readonly: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let selector = format!("sidebar-branch:{project_id}:{}", branch.name);
    let pid = project_id.to_string();
    let bname = branch.name.clone();
    let inspect_name = branch.name.clone();
    let is_active = branch.active;
    let ink = if is_inspected_readonly {
        theme::accent()
    } else if is_active {
        theme::text()
    } else {
        theme::text_muted()
    };
    div()
        .id(SharedString::from(selector.clone()))
        .child(crate::steady::mark(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .min_w_0()
        .h(px(23.0))
        .pl(px(26.0))
        .pr(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .text_size(px(12.5))
        .when(is_inspected_readonly, |row| {
            row.bg(theme::chosen_on_canvas())
        })
        .hover(|s| s.bg(theme::hover_bg()))
        .focus_row(theme::chosen_on_canvas())
        .tooltip(crate::widgets::text_tooltip(if is_active {
            if unfolded {
                "Current branch. Click to fold its runs.".to_owned()
            } else {
                "Current branch. Click to show its runs.".to_owned()
            }
        } else {
            format!("Look at {} without leaving your branch", branch.name)
        }))
        .on_click(cx.listener(move |model, _, window, cx| {
            if is_open_project && !is_active {
                model.dispatch_ui_command(
                    UiCommand::InspectBranch(Some(inspect_name.clone())),
                    "projects-sidebar-branch",
                    window,
                    cx,
                );
            } else if is_open_project && is_active && model.inspected_branch.is_some() {
                model.dispatch_ui_command(
                    UiCommand::InspectBranch(None),
                    "projects-sidebar-branch",
                    window,
                    cx,
                );
            } else {
                model.toggle_sidebar_branch(&pid, &bname, cx);
            }
        }))
        .child(crate::animated_icon::AnimatedIcon::interactive(
            format!("sidebar-branch-icon:{project_id}:{}", branch.name),
            Icon::GitBranch,
            px(12.0),
            if is_inspected_readonly {
                theme::accent()
            } else {
                theme::text_muted()
            },
        ))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(ink)
                .child(branch.name.clone()),
        )
        .when(is_active, |row| {
            row.child(
                div()
                    .flex_shrink_0()
                    .h(px(16.0))
                    .px(px(4.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(theme::mix(theme::accent(), theme::border(), 0.4))
                    .flex()
                    .items_center()
                    .text_size(px(10.5))
                    .text_color(theme::accent())
                    .child("current"),
            )
        })
        .when(!is_active, |row| {
            let note = if is_inspected_readonly {
                "read-only".to_owned()
            } else {
                note.unwrap_or_default()
            };
            row.when(!note.is_empty(), |row| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(format!("· {note}")),
                )
            })
        })
        .into_any_element()
}

fn project_row(
    entry: &ProjectSessions,
    open_project: bool,
    unfolded: bool,
    charted: Option<String>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = entry.project.id.clone();
    let sky_id = format!("sidebar-sky:{id}");
    let selector = format!("sidebar-project:{id}");
    let toggle_id = id.clone();
    let path = entry.project.workspace_path.clone();
    let switch_id = id.clone();
    let needs = entry
        .sessions
        .iter()
        .filter(|session| ExecutionPriority::from_session(session) == ExecutionPriority::NeedsYou)
        .count();
    let state_id = format!("sidebar-project-state:{id}");
    let mark = match entry.state {
        SessionState::Waiting => StateMark::NeedsYou,
        SessionState::Running => StateMark::Running,
        _ => StateMark::Never,
    };
    let (start_id, start_path) = (
        entry.project.id.clone(),
        entry.project.workspace_path.clone(),
    );
    let button = |selector: String, glyph: Icon, tip: &'static str| {
        let debug = selector.clone();
        div()
            .id(SharedString::from(selector))
            .debug_selector(move || debug.clone())
            .tab_index(0)
            .flex_shrink_0()
            .size(px(22.0))
            .rounded(px(6.0))
            .row_corners()
            .flex()
            .items_center()
            .justify_center()
            .hover(|style| style.bg(theme::surface_hover()))
            .focus_row(theme::chosen_on_canvas())
            .tooltip(crate::widgets::text_tooltip(tip))
            .child(crate::animated_icon::AnimatedIcon::interactive(
                format!("sidebar-project-icon:{}:{glyph:?}", entry.project.id),
                glyph,
                px(13.0),
                theme::text_subtle(),
            ))
    };
    div()
        .id(SharedString::from(selector.clone()))
        .child(crate::steady::mark(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .min_w_0()
        .h(px(30.0))
        .pl(px(10.0))
        .pr(px(6.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(|style| style.bg(theme::hover_bg()))
        .focus_row(theme::chosen_on_canvas())
        .tooltip(crate::widgets::text_tooltip(crate::widgets::display_path(
            &entry.project.workspace_path,
        )))
        .on_click(cx.listener(move |model, _, _, cx| {
            model.toggle_sidebar_project(toggle_id.clone(), cx);
        }))
        .child(
            div()
                .debug_selector(move || state_id.clone())
                .flex_shrink_0()
                .child(state_mark(
                    format!("sidebar-project-mark:{id}"),
                    mark,
                    px(14.0),
                )),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.5))
                .font_weight(theme::strong())
                .text_color(if open_project {
                    theme::accent()
                } else {
                    theme::text()
                })
                .child(entry.project.name.clone()),
        )
        .when_some(charted, |row, charted| {
            row.child(
                div()
                    .id(SharedString::from(sky_id.clone()))
                    .debug_selector(move || sky_id.clone())
                    .flex_shrink_0()
                    .font_family(theme::code_font())
                    .text_size(px(11.0))
                    .text_color(theme::text_muted())
                    .tooltip(crate::widgets::text_tooltip(format!(
                        "{charted} of the code has Stars in the Sky"
                    )))
                    .child(format!("Sky {charted}")),
            )
        })
        .when(needs > 0, |row| {
            row.child(
                div()
                    .flex_shrink_0()
                    .min_w(px(21.0))
                    .h(px(18.0))
                    .px(px(6.0))
                    .rounded_full()
                    .bg(theme::needs_soft())
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .font_weight(theme::strong())
                    .text_color(theme::words(theme::needs()))
                    .child(needs.to_string()),
            )
        })
        .when(!unfolded, |row| {
            row.child(crate::widgets::icon(
                Icon::ChevronRight,
                px(12.0),
                theme::text_subtle(),
            ))
        })
        .child({
            let (id, path) = (start_id, start_path);
            button(
                format!("sidebar-start:{id}"),
                Icon::Play,
                "Start an implementation",
            )
            .on_click(cx.listener(move |model, _, window, cx| {
                cx.stop_propagation();
                model.start_in_project(&id, path.clone(), window, cx);
            }))
        })
        .when(open_project, |row| {
            row.child(
                button(
                    format!("sidebar-new:{}", entry.project.id),
                    Icon::Plus,
                    "New work in this project",
                )
                .on_click(cx.listener(|model, _, window, cx| {
                    cx.stop_propagation();
                    model.dispatch_ui_command(UiCommand::NewWork, "projects-sidebar", window, cx);
                })),
            )
        })
        .when(!open_project, |row| {
            row.child(
                button(
                    format!("sidebar-open:{}", entry.project.id),
                    Icon::FolderOpen,
                    "Open this project",
                )
                .on_click(cx.listener(move |model, _, window, cx| {
                    model.dispatch_ui_command(
                        UiCommand::SelectProject {
                            project_id: switch_id.clone(),
                            workspace_path: path.clone(),
                        },
                        "projects-sidebar",
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                })),
            )
        })
        .into_any_element()
}

/// A row that shows the selection: a soft fill and a bar on its edge, readable in both themes.
pub(crate) fn selectable_row(selector: String, selected: bool) -> gpui::Stateful<gpui::Div> {
    let debug = selector.clone();
    div()
        .id(SharedString::from(selector.clone()))
        .child(crate::steady::mark(selector))
        .debug_selector(move || debug.clone())
        .tab_index(0)
        .min_w_0()
        .border_l_2()
        .border_color(if selected {
            theme::accent().into()
        } else {
            gpui::transparent_black()
        })
        .cursor_pointer()
        .when(selected, |row| row.bg(theme::chosen_on_canvas()))
        .when(!selected, |row| {
            row.hover(|style| style.bg(theme::hover_bg()))
        })
}

/// A run in two lines: what runs and since when, then who has the turn and on which model.
fn run_row(
    entry: &ProjectSessions,
    session: &SessionEntry,
    open_project: bool,
    selected: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let priority = ExecutionPriority::from_session(session);
    let time = session_time(session, priority);
    let (who, models) = session_turn(session, priority);
    let number = session
        .run
        .as_ref()
        .map(|run| run.number)
        .filter(|number| *number > 0);
    let project_id = entry.project.id.clone();
    let (kind, id) = (session.kind, session.id.clone());
    selectable_row(format!("sidebar-session:{}", session.id), selected)
        .pl(px(32.0))
        .pr(px(10.0))
        .py(px(5.0))
        .focus_row(theme::chosen_on_canvas())
        .flex()
        .gap(px(8.0))
        .tooltip(crate::widgets::text_tooltip(session_summary(
            session,
            priority,
            open_project,
        )))
        .on_click(cx.listener(move |model, _, window, cx| {
            model.open_sidebar_session(&project_id, kind, id.clone(), Some(window), cx);
        }))
        .child(
            div()
                .flex_shrink_0()
                .w(px(16.0))
                .h(px(18.0))
                .flex()
                .items_center()
                .justify_center()
                .child(state_mark(
                    format!("sidebar-sess-glyph:{}", session.id),
                    priority.mark(),
                    px(14.0),
                )),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .h(px(18.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.0))
                                .text_color(if priority == ExecutionPriority::Cancelled {
                                    theme::gray()
                                } else {
                                    theme::text()
                                })
                                .child(session.title.clone()),
                        )
                        .when_some(number, |line, number| {
                            line.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(13.0))
                                    .text_color(theme::text_subtle())
                                    .child(format!("#{number}")),
                            )
                        })
                        .when_some(time, |line, time| {
                            line.child(div().flex_1()).child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(theme::code_font())
                                    .text_size(px(11.0))
                                    .text_color(theme::text_subtle())
                                    .child(time),
                            )
                        }),
                )
                .child(
                    div()
                        .h(px(18.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(theme::text_muted())
                                .child(who),
                        )
                        .child(crate::pipelines_v4::terminals_tab::model_chip(&models)),
                ),
        )
        .into_any_element()
}

/// A feature or a conversation: one quiet line under the runs of its project.
fn session_row(
    entry: &ProjectSessions,
    session: &SessionEntry,
    open_project: bool,
    selected: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let glyph = match session.kind {
        SessionKind::Feature => AppView::Forge.icon(),
        SessionKind::Conversation => AppView::Chat.icon(),
        SessionKind::Pulsation | SessionKind::Pipeline => AppView::Agents.icon(),
    };
    let priority = ExecutionPriority::from_session(session);
    let project_id = entry.project.id.clone();
    let (kind, id) = (session.kind, session.id.clone());
    selectable_row(format!("sidebar-session:{}", session.id), selected)
        .h(px(24.0))
        .pl(px(24.0))
        .pr(px(10.0))
        .focus_row(theme::chosen_on_canvas())
        .flex()
        .items_center()
        .gap(px(8.0))
        .tooltip(crate::widgets::text_tooltip(session_summary(
            session,
            priority,
            open_project,
        )))
        .on_click(cx.listener(move |model, _, window, cx| {
            model.open_sidebar_session(&project_id, kind, id.clone(), Some(window), cx);
        }))
        .child(crate::widgets::icon(glyph, px(12.0), theme::text_subtle()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child(session.title.clone()),
        )
        .when(session.pinned, |row| {
            let selector = format!("sidebar-pinned:{}", session.id);
            row.child(
                div()
                    .debug_selector(move || selector.clone())
                    .flex_shrink_0()
                    .child(crate::widgets::icon(
                        Icon::Pin,
                        px(11.0),
                        theme::text_subtle(),
                    )),
            )
        })
        .when(
            matches!(
                priority,
                ExecutionPriority::NeedsYou | ExecutionPriority::Running
            ),
            |row| {
                row.child(state_mark(
                    format!("sidebar-sess-glyph:{}", session.id),
                    priority.mark(),
                    px(12.0),
                ))
            },
        )
        .into_any_element()
}

impl AppModel {
    pub(crate) fn observe_projects_sidebar_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        let focus = self
            .projects_sidebar
            .focus
            .get_or_insert_with(|| SidebarFocus {
                panel: cx.focus_handle(),
                trigger: cx.focus_handle().tab_index(0).tab_stop(true),
                owned: false,
                _lost: cx.on_focus_lost(window, |model, window, _| {
                    let shown = sidebar_shown(model, window);
                    let Some(focus) = model.projects_sidebar.focus.as_mut() else {
                        return;
                    };
                    if !std::mem::take(&mut focus.owned) {
                        return;
                    }
                    if shown {
                        focus.panel.focus(window);
                    } else {
                        focus.trigger.focus(window);
                    }
                }),
            });
        focus.owned = focus.panel.contains_focused(window, cx);
        focus.trigger.clone()
    }

    pub(crate) fn set_projects_sidebar_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.projects_sidebar
            .order_guard
            .set_hovered(hovered, Instant::now());
        if !hovered {
            if self.projects_sidebar.order_guard.flush_due(Instant::now()) {
                cx.notify();
            } else if !self.projects_sidebar.order_guard.pending.is_empty() {
                self.schedule_projects_sidebar_debounce_wakeup(cx);
            }
        }
    }

    pub(crate) fn schedule_projects_sidebar_debounce_wakeup(&mut self, cx: &mut Context<Self>) {
        if self.projects_sidebar.debounce_task.is_some()
            || self.projects_sidebar.order_guard.pending.is_empty()
        {
            return;
        }
        self.projects_sidebar.debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REORDER_DEBOUNCE).await;
            let _ = this.update(cx, |model, cx| {
                model.projects_sidebar.debounce_task = None;
                model.flush_projects_sidebar_debounce(cx);
            });
        }));
    }

    pub(crate) fn flush_projects_sidebar_debounce(&mut self, cx: &mut Context<Self>) {
        if self.projects_sidebar.order_guard.flush_due(Instant::now()) {
            cx.notify();
        } else if !self.projects_sidebar.order_guard.hovered
            && !self.projects_sidebar.order_guard.pending.is_empty()
        {
            self.schedule_projects_sidebar_debounce_wakeup(cx);
        }
    }

    pub(crate) fn toggle_projects_sidebar(&mut self, cx: &mut Context<Self>) {
        self.projects_sidebar.user_toggled = true;
        self.projects_sidebar.open = !self.projects_sidebar.open;
        self.refresh_projects_sidebar(cx);
        cx.notify();
    }

    pub(crate) fn toggle_sidebar_branch(
        &mut self,
        project_id: &str,
        branch: &str,
        cx: &mut Context<Self>,
    ) {
        let key = format!("{project_id}:{branch}");
        if !self.projects_sidebar.folded_branches.remove(&key) {
            self.projects_sidebar.folded_branches.insert(key);
        }
        cx.notify();
    }

    /// Reads the recent sessions of every project. The history of the panel and the header read
    /// them too, so a closed sidebar is kept up to date.
    pub(crate) fn refresh_projects_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.projects_sidebar.loading {
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        self.projects_sidebar.loading = true;
        let open_project = self.open_project_id(cx);
        // A closed sidebar shows no branch: it only keeps the names it had.
        let known = self
            .projects_sidebar
            .branch_names
            .clone()
            .filter(|names| Some(&names.project_id) == open_project.as_ref());
        let fresh = known
            .as_ref()
            .is_some_and(|names| names.read_at.elapsed() < BRANCHES_FOR);
        let ask_git = !fresh && (self.projects_sidebar.open || known.is_none());
        let runtime = core.runtime_handle().clone();
        self.projects_sidebar.task = Some(cx.spawn(async move |this, cx| {
            let read = runtime
                .spawn_blocking(move || {
                    let projects = core
                        .persistence()
                        .project_sessions(SESSIONS_PER_KIND)
                        .map_err(|error| error.to_string())?;
                    let names = open_project.and_then(|id| {
                        if !ask_git {
                            return known;
                        }
                        let found = core.list_sky_branches(&id).ok()?;
                        Some(BranchNames {
                            project_id: id,
                            current: found.current_branch,
                            local: found.local_branches,
                            read_at: std::time::Instant::now(),
                        })
                    });
                    Ok::<_, String>((projects, names, core.persistence().cli_units()))
                })
                .await;
            let _ = this.update(cx, |model, cx| {
                let sidebar = &mut model.projects_sidebar;
                sidebar.loading = false;
                let (projects, error) = match read {
                    Ok(Ok(read)) => (Some(read), None),
                    Ok(Err(error)) => (None, Some(SharedString::from(error))),
                    Err(error) => (None, Some(SharedString::from(error.to_string()))),
                };
                let mut changed = sidebar.error != error;
                sidebar.error = error;
                let mut runs_moved = false;
                if let Some((projects, names, units)) = projects {
                    let branches: HashMap<_, _> = names
                        .iter()
                        .filter_map(|names| {
                            let entry = projects
                                .iter()
                                .find(|entry| entry.project.id == names.project_id)?;
                            Some((
                                names.project_id.clone(),
                                branch_entries(&names.current, &names.local, &entry.sessions),
                            ))
                        })
                        .collect();
                    runs_moved = projects != sidebar.projects;
                    changed |= runs_moved || branches != sidebar.branches_by_project;
                    sidebar.projects = projects;
                    sidebar.branches_by_project = branches;
                    sidebar.branch_names = names;
                    let state = &mut model.pipelines_v4;
                    changed |= (state.cli_active_units, state.cli_cap) != units;
                    (state.cli_active_units, state.cli_cap) = units;
                }
                model.follow_pipelines_v4(runs_moved, cx);
                model.follow_pulse_history(runs_moved, cx);
                model.follow_home(runs_moved, cx);
                model.follow_forge_v4(runs_moved, cx);
                if changed {
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn toggle_sidebar_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        let toggled = &mut self.projects_sidebar.toggled;
        if !toggled.remove(&project_id) {
            toggled.insert(project_id);
        }
        cx.notify();
    }

    /// Switches to another project while preserving the current project's place (`UF8`).
    #[allow(dead_code)]
    pub(crate) fn open_sidebar_project(&mut self, workspace_path: String, cx: &mut Context<Self>) {
        self.capture_current_project_place(cx);
        self.open_selected_workspace(workspace_path, cx);
    }

    /// Goes to a session of the open project, synchronizing selection across views (`UF5`).
    pub(crate) fn open_sidebar_session(
        &mut self,
        project_id: &str,
        kind: SessionKind,
        id: String,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if !self.is_opening_visit() {
            self.forget_visit();
            self.leave_checkpoint_review(cx);
        }
        let open_project = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(AsRef::as_ref)
            == Some(project_id);
        if !open_project {
            let path = self
                .projects_sidebar
                .projects
                .iter()
                .find(|entry| entry.project.id == project_id)
                .map(|entry| entry.project.workspace_path.clone());
            self.projects_sidebar.pending_session = Some((project_id.to_owned(), kind, id));
            if let Some(path) = path {
                if let Some(window) = window {
                    self.dispatch_ui_command(
                        UiCommand::SelectProject {
                            project_id: project_id.to_owned(),
                            workspace_path: path,
                        },
                        "projects-sidebar-session",
                        window,
                        cx,
                    );
                } else {
                    self.switch_project_preserving_place(project_id, path, cx);
                }
                if self.workspace_backend.is_none() {
                    self.apply_pending_sidebar_session(project_id, cx);
                }
            }
            return;
        }
        self.activate_sidebar_session(project_id, kind, id, window, cx);
    }

    /// Goes to the tasks an implementation starts from, opening their project first.
    pub(crate) fn start_in_project(
        &mut self,
        project_id: &str,
        workspace_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open_project_id(cx).as_deref() == Some(project_id) {
            self.forge_action(crate::forge::ForgeAction::OpenBacklog, cx);
            return;
        }
        self.projects_sidebar.pending_start = Some(project_id.to_owned());
        self.dispatch_ui_command(
            UiCommand::SelectProject {
                project_id: project_id.to_owned(),
                workspace_path,
            },
            "projects-sidebar-start",
            window,
            cx,
        );
    }

    pub(crate) fn apply_pending_sidebar_session(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self
            .projects_sidebar
            .pending_start
            .take_if(|pending| pending == project_id)
            .is_some()
        {
            self.forge_action(crate::forge::ForgeAction::OpenBacklog, cx);
        }
        if let Some((pid, kind, id)) = self.projects_sidebar.pending_session.take() {
            if pid == project_id {
                self.activate_sidebar_session(&pid, kind, id, None, cx);
            } else {
                self.projects_sidebar.pending_session = Some((pid, kind, id));
            }
        }
    }

    fn activate_sidebar_session(
        &mut self,
        project_id: &str,
        kind: SessionKind,
        id: String,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        // In the Observatory, an execution is what it read of the Sky (`R17`).
        if self.active_view() == AppView::Vault
            && !self.sees_vault_files()
            && matches!(kind, SessionKind::Pulsation | SessionKind::Pipeline)
        {
            self.want_in_observatory(crate::observatory_v4::Wanted::Reading(id), cx);
            cx.notify();
            return;
        }
        match kind {
            SessionKind::Pulsation => {
                if let Some(window) = window {
                    self.dispatch_ui_command(
                        UiCommand::SelectExecution {
                            project_id: project_id.to_owned(),
                            execution_id: id,
                        },
                        "projects-sidebar-session",
                        window,
                        cx,
                    );
                    self.dispatch_ui_command(
                        UiCommand::Navigate(AppView::Pulsations),
                        "projects-sidebar-session",
                        window,
                        cx,
                    );
                } else {
                    self.dispatch_ui_command_no_window(
                        UiCommand::SelectExecution {
                            project_id: project_id.to_owned(),
                            execution_id: id,
                        },
                        "projects-sidebar-session",
                        cx,
                    );
                    self.dispatch_ui_command_no_window(
                        UiCommand::Navigate(AppView::Pulsations),
                        "projects-sidebar-session",
                        cx,
                    );
                }
            }
            SessionKind::Pipeline => {
                self.select_view(AppView::Agents, cx);
                let pipeline = self
                    .projects_sidebar
                    .projects
                    .iter()
                    .flat_map(|entry| &entry.sessions)
                    .find(|session| session.id == id)
                    .and_then(|session| session.run.as_ref()?.pipeline_id.clone());
                if let Some(pipeline) = pipeline {
                    self.open_pipeline_in_v4(pipeline, Some(id), cx);
                }
            }
            SessionKind::Feature => {
                self.show_in_forge(&id, cx);
            }
            SessionKind::Conversation => {
                if self.floating(&id) {
                    self.expand_companion_chat(id, cx);
                } else {
                    self.show_companion_conversation(id, cx);
                    self.select_view(AppView::Chat, cx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, status: SessionStatus) -> SessionEntry {
        SessionEntry {
            kind: SessionKind::Pulsation,
            id: id.into(),
            title: id.into(),
            detail: "Code".into(),
            state: status.state(),
            status,
            pinned: false,
            updated_at: chrono::Utc::now().to_rfc3339(),
            run: Some(ikore_core::persistence_service::SessionRun {
                number: 7,
                pipeline_id: None,
                branch: None,
                agents: Vec::new(),
                started_at: (chrono::Utc::now() - chrono::Duration::minutes(12)).to_rfc3339(),
                finished_at: None,
                waiting_until: None,
                background: false,
            }),
        }
    }

    fn project(id: &str, state: SessionState) -> ProjectSessions {
        ProjectSessions {
            project: ikore_core::persistence_service::Project {
                id: id.into(),
                name: id.into(),
                workspace_path: format!("C:/{id}"),
                is_archived: false,
                created_at: String::new(),
                updated_at: String::new(),
                last_opened_at: None,
            },
            sessions: Vec::new(),
            state,
        }
    }

    #[test]
    fn what_asks_for_the_developer_comes_first_and_only_failures_are_red() {
        let items = vec![
            session("done", SessionStatus::Completed),
            session("cancelled", SessionStatus::Cancelled),
            session("queued", SessionStatus::Queued),
            session("unconfirmed", SessionStatus::Unconfirmed),
            session("quota", SessionStatus::WaitingQuota),
            session("running", SessionStatus::Running),
            session("failed", SessionStatus::Failed),
            session("needs", SessionStatus::NeedsYou),
        ];
        let sorted: Vec<&str> = sort_sessions_by_priority(&items)
            .into_iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(
            sorted,
            vec![
                "needs",
                "failed",
                "running",
                "quota",
                "unconfirmed",
                "queued",
                "cancelled",
                "done",
            ]
        );
        let red: Vec<&str> = items
            .iter()
            .filter(|item| ExecutionPriority::from_session(item).mark() == StateMark::Failed)
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(red, ["failed"]);
    }

    #[test]
    fn reorder_debounce_waits_3s_and_freezes_while_hovered_uf2() {
        let mut guard = SidebarOrderGuard::default();
        let t0 = Instant::now();
        let initial = vec!["a".into(), "b".into(), "c".into()];
        assert_eq!(guard.resolve("p1", initial.clone(), t0), initial);

        // Priority changes so "c" should rise above "a": must NOT jump immediately.
        let reordered = vec!["c".into(), "a".into(), "b".into()];
        assert_eq!(
            guard.resolve("p1", reordered.clone(), t0 + Duration::from_secs(1)),
            initial
        );
        assert_eq!(
            guard.resolve("p1", reordered.clone(), t0 + Duration::from_millis(3500)),
            initial
        );

        // Hover freezes reordering even past 3 s.
        guard.set_hovered(true, t0 + Duration::from_millis(3600));
        assert_eq!(
            guard.resolve("p1", reordered.clone(), t0 + Duration::from_secs(10)),
            initial
        );

        // Unhover restarts the 3 s countdown cleanly.
        guard.set_hovered(false, t0 + Duration::from_secs(11));
        assert_eq!(
            guard.resolve("p1", reordered.clone(), t0 + Duration::from_secs(13)),
            initial
        );
        // After >= 3 s without hover, the new order commits!
        assert_eq!(
            guard.resolve("p1", reordered.clone(), t0 + Duration::from_secs(15)),
            reordered
        );
    }

    #[test]
    fn sidebar_default_open_is_false_on_focus_screens_and_true_on_ops_screens() {
        for closed_view in [
            AppView::Home,
            AppView::Forge,
            AppView::Learning,
            AppView::Chat,
            AppView::Notes,
            AppView::Workspace,
        ] {
            assert!(
                !ProjectsSidebar::default_open_for_view(closed_view),
                "{closed_view:?}"
            );
        }
        for open_view in [
            AppView::Pulsations,
            AppView::Vault,
            AppView::Agents,
            AppView::Logs,
        ] {
            assert!(
                ProjectsSidebar::default_open_for_view(open_view),
                "{open_view:?}"
            );
        }
    }

    #[test]
    fn the_open_project_and_the_live_ones_start_unfolded() {
        let mut sidebar = ProjectsSidebar::default();
        let quiet = project("quiet", SessionState::Idle);
        let live = project("live", SessionState::Waiting);
        assert!(sidebar.unfolded(&quiet, true));
        assert!(!sidebar.unfolded(&quiet, false));
        assert!(sidebar.unfolded(&live, false));
        sidebar.toggled.insert("quiet".into());
        sidebar.toggled.insert("live".into());
        assert!(!sidebar.unfolded(&quiet, true));
        assert!(!sidebar.unfolded(&live, false));
    }

    #[test]
    fn a_session_says_where_it_stands_and_that_another_project_opens() {
        let run = session("Add the report", SessionStatus::NeedsYou);
        let priority = ExecutionPriority::from_session(&run);
        assert_eq!(
            session_summary(&run, priority, true),
            "Add the report · Implementation run · needs you · 12m"
        );
        assert_eq!(
            session_summary(&run, priority, false),
            "Add the report · Implementation run · needs you · 12m. Opens its project."
        );
    }

    #[test]
    fn a_run_stays_under_the_branch_it_started_on() {
        let mut there = session("there", SessionStatus::Running);
        there.run.as_mut().unwrap().branch = Some("feat/zoom".into());
        let mut gone = session("gone", SessionStatus::Completed);
        gone.run.as_mut().unwrap().branch = Some("feat/deleted".into());
        let sessions = [session("here", SessionStatus::Running), there, gone];
        let branches = branch_entries("main", &["feat/zoom".into(), "main".into()], &sessions);
        let runs: Vec<(&str, bool, Vec<&str>)> = branches
            .iter()
            .map(|branch| {
                let ids = branch.execution_ids.iter().map(String::as_str).collect();
                (branch.name.as_str(), branch.active, ids)
            })
            .collect();
        assert_eq!(
            runs,
            [
                ("main", true, vec!["here", "gone"]),
                ("feat/zoom", false, vec!["there"]),
            ]
        );
    }
}
