//! The v4 Projects sidebar (`Projects → Branches → Executions`), with strict priority sorting
//! and a 3-second reorder debounce + hover freeze (`UF2`, `N165`, `N236`).
//!
//! Priority order (highest first):
//! 1. `NeedsYou` (amber)
//! 2. `Failed` (red — the only status rendered in red)
//! 3. `Running` (blue + running duration)
//! 4. `WaitingQuota` (amber)
//! 5. `Unconfirmed` (accent)
//! 6. `Queued` (subtle)
//! 7. `Cancelled` (neutral gray — never red)
//! 8. `Completed` (green + relative finish age)

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, FocusHandle, FontWeight, IntoElement, Pixels, SharedString, Subscription,
    Task, Window, div, prelude::*, px,
};
use ikore_core::persistence_service::{ProjectSessions, SessionEntry, SessionKind, SessionState};

use crate::app_model::{AppModel, AppView};
use crate::icons::Icon;
use crate::shell_commands::UiCommand;
use crate::theme;

pub(crate) const PROJECTS_SIDEBAR_WIDTH: Pixels = px(240.0);
/// Window width under which the sidebar stays closed so the centre view keeps its minimum width.
pub(crate) const PROJECTS_SIDEBAR_MIN_WINDOW: Pixels = px(1000.0);
/// Sessions of each kind listed under a project.
const SESSIONS_PER_KIND: usize = 5;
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
        let detail = session.detail.to_ascii_lowercase();
        match session.state {
            SessionState::Waiting => {
                if detail.contains("quota") {
                    Self::WaitingQuota
                } else if detail.contains("unconfirmed") {
                    Self::Unconfirmed
                } else {
                    Self::NeedsYou
                }
            }
            SessionState::Failed => Self::Failed,
            SessionState::Running => Self::Running,
            SessionState::Done => {
                if detail.contains("cancel") {
                    Self::Cancelled
                } else {
                    Self::Completed
                }
            }
            SessionState::Idle => {
                if detail.contains("cancel") {
                    Self::Cancelled
                } else if detail.contains("queue") {
                    Self::Queued
                } else if detail.contains("unconfirmed") {
                    Self::Unconfirmed
                } else if detail.contains("quota") {
                    Self::WaitingQuota
                } else {
                    Self::Completed
                }
            }
        }
    }

    pub(crate) fn color(self) -> gpui::Rgba {
        match self {
            Self::NeedsYou => theme::needs(),
            Self::Failed => theme::danger(),
            Self::Running => theme::running(),
            Self::WaitingQuota => theme::amber(),
            Self::Unconfirmed => theme::accent(),
            Self::Queued => theme::text_muted(),
            Self::Cancelled => theme::gray(),
            Self::Completed => theme::success(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs you",
            Self::Failed => "failed",
            Self::Running => "running",
            Self::WaitingQuota => "waiting quota",
            Self::Unconfirmed => "unconfirmed",
            Self::Queued => "queued",
            Self::Cancelled => "cancelled",
            Self::Completed => "completed",
        }
    }
}

/// Optional branch metadata attached to a project in the tree (used for multi-branch workspaces
/// and visual QA fixtures).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SidebarBranchEntry {
    pub(crate) name: String,
    pub(crate) active: bool,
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
    /// Optional explicit branch groupings per project ID (when absent, a single active branch
    /// node is synthesized for the project's sessions).
    pub(crate) branches_by_project: HashMap<String, Vec<SidebarBranchEntry>>,
    pub(crate) error: Option<SharedString>,
    /// Projects the developer folded or unfolded by hand. The open project starts unfolded and
    /// the others folded.
    toggled: HashSet<String>,
    /// Folded branch keys (`"{project_id}:{branch}"`).
    folded_branches: HashSet<String>,
    /// 3 s reorder debounce & hover freeze guard (`UF2`, `N165`).
    pub(crate) order_guard: SidebarOrderGuard,
    /// Tracks whether the user manually toggled the sidebar so view defaults don't fight them.
    pub(crate) user_toggled: bool,
    /// Pending session click carried across an asynchronous project switch.
    pending_session: Option<(String, SessionKind, String)>,
    debounce_task: Option<Task<()>>,
    loading: bool,
    task: Option<Task<()>>,
    focus: Option<SidebarFocus>,
}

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
    pub(crate) fn unfolded(&self, project_id: &str, open_project: bool) -> bool {
        open_project != self.toggled.contains(project_id)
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

/// The sidebar is open and the window has room for it.
pub(crate) fn sidebar_shown(model: &AppModel, window: &Window) -> bool {
    model.projects_sidebar.open && window.viewport_size().width >= PROJECTS_SIDEBAR_MIN_WINDOW
}

fn state_color(state: SessionState) -> gpui::Rgba {
    match state {
        SessionState::Waiting => theme::needs(),
        SessionState::Running => theme::running(),
        SessionState::Failed => theme::danger(),
        SessionState::Done => theme::success(),
        SessionState::Idle => theme::text_subtle(),
    }
}

fn session_glyph(id: impl Into<SharedString>, priority: ExecutionPriority) -> AnyElement {
    let glyph = match priority {
        ExecutionPriority::NeedsYou | ExecutionPriority::WaitingQuota => {
            crate::animated_icon::StatusGlyph::Attention
        }
        ExecutionPriority::Running => crate::animated_icon::StatusGlyph::Loading,
        ExecutionPriority::Failed => crate::animated_icon::StatusGlyph::Error,
        ExecutionPriority::Completed => crate::animated_icon::StatusGlyph::Success,
        ExecutionPriority::Unconfirmed
        | ExecutionPriority::Queued
        | ExecutionPriority::Cancelled => crate::animated_icon::StatusGlyph::Idle,
    };
    crate::animated_icon::status_glyph(id, glyph, px(12.0), priority.color())
}

fn project_glyph(id: impl Into<SharedString>, state: SessionState) -> AnyElement {
    let glyph = match state {
        SessionState::Waiting => crate::animated_icon::StatusGlyph::Attention,
        SessionState::Running => crate::animated_icon::StatusGlyph::Loading,
        SessionState::Failed => crate::animated_icon::StatusGlyph::Error,
        SessionState::Done => crate::animated_icon::StatusGlyph::Success,
        SessionState::Idle => crate::animated_icon::StatusGlyph::Idle,
    };
    crate::animated_icon::status_glyph(id, glyph, px(12.0), state_color(state))
}

fn kind_label(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Pulsation => "Execution",
        SessionKind::Feature => "Feature",
        SessionKind::Conversation => "Conversation",
    }
}

fn state_label(state: SessionState) -> &'static str {
    match state {
        SessionState::Waiting => "waiting on you",
        SessionState::Running => "running",
        SessionState::Failed => "failed",
        SessionState::Done => "done",
        SessionState::Idle => "idle",
    }
}

/// Compact timing hint for running (`12m`) or completed (`finished 3h ago`) executions.
fn session_time_hint(session: &SessionEntry, priority: ExecutionPriority) -> Option<String> {
    let ts = session.updated_at.trim();
    if ts.is_empty() {
        return None;
    }
    match priority {
        ExecutionPriority::Running => {
            if ts.ends_with('m') || ts.ends_with('s') || ts.ends_with('h') {
                Some(ts.to_string())
            } else {
                Some(crate::time::format_timestamp(ts))
            }
        }
        ExecutionPriority::Completed => {
            if ts.starts_with("finished ") {
                Some(ts.to_string())
            } else if ts.ends_with(" ago") {
                Some(format!("finished {ts}"))
            } else {
                Some(format!("finished {}", crate::time::format_timestamp(ts)))
            }
        }
        _ => None,
    }
}

/// What resting on a session says: its kind, where it stands and when it last changed.
fn session_summary(session: &SessionEntry, open_project: bool) -> String {
    let mut summary = format!(
        "{} · {} · {} · updated {}",
        kind_label(session.kind),
        session.detail,
        state_label(session.state),
        crate::time::format_timestamp(&session.updated_at)
    );
    if !open_project {
        summary.push_str(". Opens its project.");
    }
    summary
}

/// Sorts sessions strictly by [`ExecutionPriority`] (`NeedsYou` > `Failed` > `Running` >
/// `WaitingQuota` > `Unconfirmed` > `Queued` > `Cancelled` > `Completed`), preserving order on ties.
pub(crate) fn sort_sessions_by_priority<'a>(sessions: &'a [SessionEntry]) -> Vec<&'a SessionEntry> {
    let mut indexed: Vec<(usize, ExecutionPriority, &'a SessionEntry)> = sessions
        .iter()
        .enumerate()
        .map(|(idx, s)| (idx, ExecutionPriority::from_session(s), s))
        .collect();
    indexed.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    indexed.into_iter().map(|(_, _, s)| s).collect()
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
    let selected = [
        model.pulsations.read(cx).active_pulsation_id.clone(),
        model.forge.selected_feature.clone().map(SharedString::from),
        model.chat.read(cx).active_conversation.clone(),
    ];
    let is_selected = |session: &SessionEntry| {
        let selected = match session.kind {
            SessionKind::Pulsation => &selected[0],
            SessionKind::Feature => &selected[1],
            SessionKind::Conversation => &selected[2],
        };
        selected.as_ref().map(AsRef::as_ref) == Some(session.id.as_str())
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
        .gap_1()
        .on_hover(cx.listener(|model, hovered, _, cx| {
            model.set_projects_sidebar_hovered(*hovered, cx);
        }));

    if projects.is_empty() {
        list = list.child(
            div()
                .px_2()
                .text_sm()
                .text_color(theme::text_muted())
                .child(if loading {
                    "Reading projects…"
                } else {
                    "No project yet. Open a workspace to start one."
                }),
        );
    }

    for entry in &projects {
        let is_open = open_project.as_ref().map(AsRef::as_ref) == Some(entry.project.id.as_str());
        let unfolded = model.projects_sidebar.unfolded(&entry.project.id, is_open);
        list = list.child(project_row(entry, is_open, unfolded, cx));
        if !unfolded {
            continue;
        }
        if entry.sessions.is_empty() && !branches_map.contains_key(&entry.project.id) {
            list = list.child(
                div()
                    .pl(px(28.0))
                    .py_1()
                    .text_xs()
                    .text_color(theme::text_subtle())
                    .child("No work yet."),
            );
            continue;
        }

        let ordered_ids = ordered_by_scope
            .get(&entry.project.id)
            .cloned()
            .unwrap_or_default();
        let by_id: HashMap<&str, &SessionEntry> =
            entry.sessions.iter().map(|s| (s.id.as_str(), s)).collect();

        let branches: Vec<SidebarBranchEntry> =
            if let Some(explicit) = branches_map.get(&entry.project.id) {
                explicit.clone()
            } else {
                let branch_name = if is_open {
                    active_branch.clone()
                } else {
                    "main".into()
                };
                vec![SidebarBranchEntry {
                    name: branch_name,
                    active: true,
                    execution_ids: ordered_ids.clone(),
                }]
            };

        for branch in &branches {
            let branch_open = model
                .projects_sidebar
                .branch_unfolded(&entry.project.id, &branch.name);
            let is_inspected = is_open && inspected_branch.as_deref() == Some(branch.name.as_str());
            list = list.child(branch_row(
                &entry.project.id,
                branch,
                is_open,
                branch_open,
                is_inspected,
                cx,
            ));
            if !branch_open {
                continue;
            }
            let branch_id_set: HashSet<&str> =
                branch.execution_ids.iter().map(String::as_str).collect();
            for id in &ordered_ids {
                if !branch_id_set.contains(id.as_str()) {
                    continue;
                }
                if let Some(session) = by_id.get(id.as_str()) {
                    let row_selected = is_open && is_selected(session);
                    list = list.child(session_row(entry, session, is_open, row_selected, cx));
                }
            }
        }
    }

    Some(
        div()
            .debug_selector(|| "projects-sidebar".into())
            .when_some(focus_handle, |panel, focus| panel.track_focus(&focus))
            .w(PROJECTS_SIDEBAR_WIDTH)
            .flex_shrink_0()
            .min_h_0()
            .pb_2()
            .pr_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .px_2()
                    .pt_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_subtle())
                            .child("PROJECTS"),
                    )
                    .child(crate::widgets::info_tip(
                        "projects-sidebar",
                        "Projects, branches, and executions sorted by urgency (needs you, failed, running, waiting quota, unconfirmed, queued, cancelled, completed). Reordering waits 3 seconds and pauses while your pointer rests here. Clicking another branch inspects it read-only.",
                    )),
            )
            .when_some(error, |panel, error| {
                panel.child(
                    div()
                        .px_2()
                        .text_xs()
                        .text_color(theme::danger())
                        .child(error),
                )
            })
            .child(list)
            .into_any_element(),
    )
}

fn branch_row(
    project_id: &str,
    branch: &SidebarBranchEntry,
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
    let chevron = if unfolded {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    let ink = if is_inspected_readonly {
        theme::accent()
    } else if is_active {
        theme::text_muted()
    } else {
        theme::text_subtle()
    };
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .w_full()
        .min_w_0()
        .pl(px(16.0))
        .pr_2()
        .py(px(3.0))
        .rounded_md()
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .text_xs()
        .when(is_inspected_readonly, |row| row.bg(theme::accent_soft()))
        .hover(|s| s.bg(theme::hover_bg()))
        .tooltip(crate::widgets::text_tooltip(if is_active {
            format!("Active branch: {}", branch.name)
        } else {
            format!("Inspect branch {} (read-only)", branch.name)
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
        .child(crate::widgets::icon(
            chevron,
            px(11.0),
            theme::text_subtle(),
        ))
        .child(crate::animated_icon::AnimatedIcon::interactive(
            format!("sidebar-branch-icon:{project_id}:{}", branch.name),
            Icon::GitBranch,
            px(12.0),
            ink,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(theme::FONT_MONO)
                .text_color(ink)
                .child(branch.name.clone()),
        )
        .when(!is_active, |row| {
            row.child(
                div()
                    .px(px(4.0))
                    .rounded_sm()
                    .bg(theme::surface_raised())
                    .text_color(if is_inspected_readonly {
                        theme::accent()
                    } else {
                        theme::text_subtle()
                    })
                    .child("read-only"),
            )
        })
        .into_any_element()
}

fn project_row(
    entry: &ProjectSessions,
    open_project: bool,
    unfolded: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = entry.project.id.clone();
    let selector = format!("sidebar-project:{id}");
    let toggle_id = id.clone();
    let live = matches!(entry.state, SessionState::Waiting | SessionState::Running);
    let path = entry.project.workspace_path.clone();
    let switch_id = id.clone();
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .w_full()
        .min_w_0()
        .px_2()
        .py_1()
        .rounded_md()
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .text_sm()
        .when(open_project, |row| row.font_weight(FontWeight::MEDIUM))
        .hover(|style| style.bg(theme::hover_bg()))
        .focus_visible(|style| style.bg(theme::accent_soft()))
        .tooltip(crate::widgets::text_tooltip(crate::widgets::display_path(
            &entry.project.workspace_path,
        )))
        .on_click(cx.listener(move |model, _, _, cx| {
            model.toggle_sidebar_project(toggle_id.clone(), cx);
        }))
        .child(crate::widgets::tree_row_label(
            Some(unfolded),
            entry.project.name.clone(),
            if open_project {
                theme::text()
            } else {
                theme::text_muted()
            },
        ))
        .when(live, |row| {
            let state_id = format!("sidebar-project-state:{id}");
            let glyph_id = format!("sidebar-proj-glyph:{id}");
            row.child(
                div()
                    .debug_selector(move || state_id.clone())
                    .child(project_glyph(glyph_id, entry.state)),
            )
        })
        .when(!open_project, |row| {
            let open_id = format!("sidebar-open:{id}");
            let selector = open_id.clone();
            row.child(
                div()
                    .id(SharedString::from(open_id))
                    .debug_selector(move || selector.clone())
                    .tab_index(0)
                    .flex_shrink_0()
                    .size(px(22.0))
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|style| style.bg(theme::surface_hover()))
                    .focus_visible(|style| style.bg(theme::accent_soft()))
                    .tooltip(crate::widgets::text_tooltip("Open this project"))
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
                    }))
                    .child(crate::animated_icon::AnimatedIcon::interactive(
                        format!("sidebar-open-icon:{id}"),
                        Icon::FolderOpen,
                        px(13.0),
                        theme::text_muted(),
                    )),
            )
        })
        .into_any_element()
}

fn session_row(
    entry: &ProjectSessions,
    session: &SessionEntry,
    open_project: bool,
    selected: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let selector = format!("sidebar-session:{}", session.id);
    let glyph = match session.kind {
        SessionKind::Pulsation => AppView::Pulsations.icon(),
        SessionKind::Feature => AppView::Forge.icon(),
        SessionKind::Conversation => AppView::Chat.icon(),
    };
    let priority = ExecutionPriority::from_session(session);
    let time_hint = session_time_hint(session, priority);
    let project_id = entry.project.id.clone();
    let (kind, id) = (session.kind, session.id.clone());
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .w_full()
        .min_w_0()
        .pl(px(28.0))
        .pr_2()
        .py_1()
        .rounded_md()
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .text_sm()
        .when(selected, |row| row.bg(theme::surface_hover()))
        .hover(|style| style.bg(theme::hover_bg()))
        .focus_visible(|style| style.bg(theme::accent_soft()))
        .tooltip(crate::widgets::text_tooltip(session_summary(
            session,
            open_project,
        )))
        .on_click(cx.listener(move |model, _, window, cx| {
            model.open_sidebar_session(&project_id, kind, id.clone(), Some(window), cx);
        }))
        .child(crate::widgets::icon(glyph, px(13.0), theme::text_subtle()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(if priority == ExecutionPriority::Cancelled {
                            theme::gray()
                        } else if open_project {
                            theme::text()
                        } else {
                            theme::text_muted()
                        })
                        .child(session.title.clone()),
                )
                .when_some(time_hint, |col, hint| {
                    col.child(
                        div()
                            .text_xs()
                            .font_family(theme::FONT_MONO)
                            .text_color(theme::text_subtle())
                            .truncate()
                            .child(hint),
                    )
                }),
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
        .when(session.state != SessionState::Idle, |row| {
            row.child(session_glyph(
                format!("sidebar-sess-glyph:{}", session.id),
                priority,
            ))
        })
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

    /// Reads the recent sessions of every project.
    pub(crate) fn refresh_projects_sidebar(&mut self, cx: &mut Context<Self>) {
        if !self.projects_sidebar.open || self.projects_sidebar.loading {
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        self.projects_sidebar.loading = true;
        let runtime = core.runtime_handle().clone();
        self.projects_sidebar.task = Some(cx.spawn(async move |this, cx| {
            let read = runtime
                .spawn_blocking(move || {
                    core.persistence()
                        .project_sessions(SESSIONS_PER_KIND)
                        .map_err(|error| error.to_string())
                })
                .await;
            let _ = this.update(cx, |model, cx| {
                let sidebar = &mut model.projects_sidebar;
                sidebar.loading = false;
                let (projects, error) = match read {
                    Ok(Ok(projects)) => (Some(projects), None),
                    Ok(Err(error)) => (None, Some(SharedString::from(error))),
                    Err(error) => (None, Some(SharedString::from(error.to_string()))),
                };
                let changed = sidebar.error != error
                    || projects
                        .as_ref()
                        .is_some_and(|projects| *projects != sidebar.projects);
                sidebar.error = error;
                if let Some(projects) = projects {
                    sidebar.projects = projects;
                }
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

    pub(crate) fn apply_pending_sidebar_session(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) {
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
            SessionKind::Feature => {
                self.select_view(AppView::Forge, cx);
                self.forge_action(crate::forge::ForgeAction::SelectFeature(id), cx);
            }
            SessionKind::Conversation => {
                self.select_chat_conversation(id, cx);
                self.select_view(AppView::Chat, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_session(id: &str, state: SessionState, detail: &str) -> SessionEntry {
        SessionEntry {
            kind: SessionKind::Pulsation,
            id: id.into(),
            title: id.into(),
            detail: detail.into(),
            state,
            pinned: false,
            updated_at: "now".into(),
        }
    }

    #[test]
    fn priority_order_matches_v4_spec_and_red_is_only_for_failed() {
        let items = vec![
            mock_session("done", SessionState::Done, "ok"),
            mock_session("cancelled", SessionState::Done, "cancelled by user"),
            mock_session("queued", SessionState::Idle, "queued"),
            mock_session("unconfirmed", SessionState::Waiting, "unconfirmed"),
            mock_session("quota", SessionState::Waiting, "waiting quota"),
            mock_session("running", SessionState::Running, "code"),
            mock_session("failed", SessionState::Failed, "test"),
            mock_session("needs", SessionState::Waiting, "review"),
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
        // Red (danger) is exclusively reserved for Failed; Cancelled uses neutral gray.
        assert_eq!(ExecutionPriority::Failed.color(), theme::danger());
        assert_eq!(ExecutionPriority::Cancelled.color(), theme::gray());
        assert_ne!(ExecutionPriority::Cancelled.color(), theme::danger());
        assert_ne!(ExecutionPriority::NeedsYou.color(), theme::danger());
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
    fn the_open_project_starts_unfolded_and_the_others_folded() {
        let mut sidebar = ProjectsSidebar::default();
        assert!(sidebar.unfolded("open", true));
        assert!(!sidebar.unfolded("other", false));
        sidebar.toggled.insert("open".into());
        sidebar.toggled.insert("other".into());
        assert!(!sidebar.unfolded("open", true));
        assert!(sidebar.unfolded("other", false));
    }

    #[test]
    fn a_session_says_where_it_stands_and_that_another_project_opens() {
        let session = SessionEntry {
            kind: SessionKind::Pulsation,
            id: "pulse".into(),
            title: "Add the report".into(),
            detail: "test".into(),
            state: SessionState::Waiting,
            pinned: false,
            updated_at: "now".into(),
        };
        assert_eq!(
            session_summary(&session, true),
            "Execution · test · waiting on you · updated now"
        );
        assert_eq!(
            session_summary(&session, false),
            "Execution · test · waiting on you · updated now. Opens its project."
        );
    }
}
