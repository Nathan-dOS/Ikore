//! The single right work panel (v4 spec: `N174`, `N181`, `N211`, `UF9`).
//!
//! Tabs:
//! - `Execution`: active next step (`UF9`), pipeline status, waiting-on-you, next actions, runtime
//!   health, and token usage.
//! - `History`: chronological execution and milestone timeline for the open project.
//! - Accumulable `Agent` tabs (`N174`): clicking agents opens separate closeable tabs without
//!   closing earlier ones.
//! - `Files` and `Search`: reach the open project's files from any screen.
//! - Transient `Diff`: compares a run's changes (`run_changes`).
//!
//! The legacy `Run` tab was removed (`N181`); older sessions saved with `"run"` or `"general"`
//! fall back cleanly to `Execution`. When collapsed, the panel hides completely (`N211`) and the
//! top breadcrumb line reveals the `"Show panel"` button.

use crate::appearance::geometry::{Side, Surface};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};
use ikore_core::workspace_service::{SearchMatch, SearchMode, SearchWorkspaceTextRequest};

use crate::app_model::{AppModel, AppView};
use crate::file_tree::TreeRow;
use crate::icons::Icon;
use crate::text_input::NativeTextInput;
use crate::theme;
use crate::widgets::icon;

/// Matches the panel keeps: a narrow column reads a short list, and a longer one says so.
const MAX_RESULTS: usize = 100;
pub(crate) const SEARCH_PLACEHOLDER: &str = "Search the project";
const MAX_AGENT_TABS: usize = 6;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum WorkPanelTab {
    #[default]
    Execution,
    History,
    /// Accumulable agent inspector tab (`N174`); the active agent key lives on [`WorkPanel`].
    Agent,
    Files,
    Search,
    /// A run's changes against what they replaced (PI-Desktop PD6).
    Diff,
}

impl WorkPanelTab {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Execution => "execution",
            Self::History => "history",
            Self::Agent => "agent",
            Self::Files => "files",
            Self::Search => "search",
            Self::Diff => "diff",
        }
    }

    /// The tab a saved session names; migrates legacy `"general"` and removed `"run"` (`N181`)
    /// directly to [`Self::Execution`].
    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "execution" | "general" | "run" => Some(Self::Execution),
            "history" => Some(Self::History),
            "files" => Some(Self::Files),
            "search" => Some(Self::Search),
            _ => None,
        }
    }

    /// What the session keeps of this tab. Transient `Diff` and session-scoped `Agent` tabs
    /// are not persisted as the startup tab.
    pub(crate) fn saved_id(self) -> Option<&'static str> {
        match self {
            Self::Execution | Self::History | Self::Files | Self::Search => Some(self.id()),
            Self::Agent | Self::Diff => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Execution => "Execution",
            Self::History => "History",
            Self::Agent => "Agent",
            Self::Files => "Files",
            Self::Search => "Search",
            Self::Diff => "Diff",
        }
    }

    fn tip(self) -> &'static str {
        match self {
            Self::Execution => {
                "The run on screen: the next step, its links, its files and its agents"
            }
            Self::History => "The latest runs of this project",
            Self::Agent => "The agent: what it may do and how it works",
            Self::Files => "Files: the tree of the project. A file opens in Workspace.",
            Self::Search => "Search: text in the files of the project",
            Self::Diff => "A run's changes, each file against what it replaced",
        }
    }
}

/// One open agent inspector tab inside the single right panel (`N174`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentInspectorTab {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) role: String,
    pub(crate) status: String,
    pub(crate) model: String,
    pub(crate) summary: String,
}

/// The panel's own state.
#[derive(Default)]
pub(crate) struct WorkPanel {
    pub(crate) tab: WorkPanelTab,
    /// Accumulable open agent inspector tabs (`N174`).
    pub(crate) agent_tabs: Vec<AgentInspectorTab>,
    /// Key of the currently displayed agent tab when `tab == WorkPanelTab::Agent`.
    pub(crate) active_agent_tab: Option<String>,
    search: Option<WorkSearch>,
    focus: Option<PanelFocus>,
    /// The run the Diff tab compares (PD6).
    pub(crate) diff: Option<crate::run_changes::RunDiff>,
}

impl WorkPanel {
    pub(crate) fn search_input(&self) -> Option<Entity<NativeTextInput>> {
        self.search.as_ref().map(|search| search.input.clone())
    }

    /// The panel's own focus, which takes over from a control of the panel that goes away.
    pub(crate) fn focus_handle(&self) -> Option<&FocusHandle> {
        self.focus.as_ref().map(|focus| &focus.panel)
    }

    /// Opens or focuses an accumulable agent tab without closing existing ones (`N174`).
    pub(crate) fn open_agent_tab(&mut self, entry: AgentInspectorTab) {
        let key = entry.key.clone();
        if let Some(existing) = self.agent_tabs.iter_mut().find(|t| t.key == key) {
            *existing = entry;
        } else {
            if self.agent_tabs.len() >= MAX_AGENT_TABS {
                self.agent_tabs.remove(0);
            }
            self.agent_tabs.push(entry);
        }
        self.active_agent_tab = Some(key);
        self.tab = WorkPanelTab::Agent;
    }

    /// Follows a pipeline that changed its id: the tabs of its agents stay open.
    pub(crate) fn rename_agent_tabs(&mut self, from: &str, to: &str) {
        let renamed = |key: &str| key.strip_prefix(from).map(|agent| format!("{to}{agent}"));
        for tab in &mut self.agent_tabs {
            if let Some(key) = renamed(&tab.key) {
                tab.key = key;
            }
        }
        if let Some(key) = self.active_agent_tab.as_deref().and_then(renamed) {
            self.active_agent_tab = Some(key);
        }
    }

    pub(crate) fn rename_active_agent(&mut self, name: String) {
        let active = self.active_agent_tab.as_deref();
        if let Some(tab) = self
            .agent_tabs
            .iter_mut()
            .find(|tab| Some(tab.key.as_str()) == active)
        {
            tab.label = name;
        }
    }

    /// Closes one accumulated agent tab, keeping the remaining tabs intact (`N174`).
    pub(crate) fn close_agent_tab(&mut self, key: &str) {
        let Some(pos) = self.agent_tabs.iter().position(|t| t.key == key) else {
            return;
        };
        self.agent_tabs.remove(pos);
        if self.active_agent_tab.as_deref() == Some(key) {
            self.active_agent_tab = self
                .agent_tabs
                .get(pos.saturating_sub(1))
                .or_else(|| self.agent_tabs.first())
                .map(|t| t.key.clone());
            if self.active_agent_tab.is_none() && self.tab == WorkPanelTab::Agent {
                self.tab = WorkPanelTab::Execution;
            }
        }
    }

    pub(crate) fn active_agent(&self) -> Option<&AgentInspectorTab> {
        let key = self.active_agent_tab.as_deref()?;
        self.agent_tabs.iter().find(|t| t.key == key)
    }

    pub(crate) fn owns_panel_focus(&self, handle: &FocusHandle) -> bool {
        self.focus.as_ref().is_some_and(|f| &f.panel == handle)
    }
}

struct PanelFocus {
    panel: FocusHandle,
    /// The focus was inside the panel when the shell was last drawn.
    owned: bool,
    _lost: Subscription,
}

struct WorkSearch {
    input: Entity<NativeTextInput>,
    /// The project the results belong to: after a project switch they are not shown.
    root: Option<SharedString>,
    /// The query of the results shown; the input may have moved past it.
    query: String,
    matches: Vec<SearchMatch>,
    scanned_files: usize,
    truncated: bool,
    searching: bool,
    error: Option<SharedString>,
    task: Option<Task<()>>,
}

impl WorkSearch {
    /// The results were found in the project open now.
    fn belongs_to(&self, root: Option<&SharedString>) -> bool {
        root.is_some() && self.root.as_ref() == root
    }
}

/// A muted line of the panel: an empty state or a status.
pub(crate) fn note(text: impl Into<SharedString>) -> AnyElement {
    div()
        .px_2()
        .py_1()
        .text_xs()
        .text_color(theme::text_muted())
        .child(text.into())
        .into_any_element()
}

/// The tabs of the panel: the run, its history, the agent in front and, on the right, the tools of
/// the project. The other open agents wait as small chips under the line (`N174`).
pub(crate) fn tab_strip(
    model: &AppModel,
    toggle: Option<AnyElement>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let active = model.work_panel.tab;
    let front = model.work_panel.active_agent_tab.clone();
    let agents = model.work_panel.agent_tabs.clone();
    let has_diff = model.work_panel.diff.is_some();
    let (shown, waiting): (Vec<_>, Vec<_>) = agents
        .into_iter()
        .partition(|agent| Some(&agent.key) == front.as_ref());
    let mut line = div()
        .id("work-panel-tabs")
        .debug_selector(|| "work-panel-tabs".into())
        .flex_shrink_0()
        .h(px(38.0))
        .pl(px(8.0))
        .pr(px(6.0))
        .divider(Side::Bottom)
        .flex()
        .items_center()
        .child(text_tab(WorkPanelTab::Execution, active, cx))
        .child(text_tab(WorkPanelTab::History, active, cx));
    for agent in shown {
        line = line.child(agent_tab_button(
            agent,
            active == WorkPanelTab::Agent,
            false,
            cx,
        ));
    }
    if has_diff {
        line = line.child(text_tab(WorkPanelTab::Diff, active, cx));
    }
    line = line.child(div().flex_1()).children(
        [
            (WorkPanelTab::Files, Icon::Folder),
            (WorkPanelTab::Search, Icon::Search),
        ]
        .map(|(tab, glyph)| icon_tab(tab, glyph, active, cx)),
    );
    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(line.children(toggle))
        .when(!waiting.is_empty(), |strip| {
            strip.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .divider(Side::Bottom)
                    .flex()
                    .flex_wrap()
                    .gap(px(5.0))
                    .children(
                        waiting
                            .into_iter()
                            .map(|agent| agent_tab_button(agent, false, true, cx))
                            .collect::<Vec<_>>(),
                    ),
            )
        })
        .into_any_element()
}

/// A tab of text with the accent line under the one in front.
pub(crate) fn tab_frame(selector: String, selected: bool) -> gpui::Stateful<gpui::Div> {
    let debug = selector.clone();
    div()
        .id(SharedString::from(selector))
        .debug_selector(move || debug.clone())
        .tab_index(0)
        .flex_shrink_0()
        .h_full()
        .px(px(8.0))
        .border_b_2()
        .border_color(if selected {
            theme::accent().into()
        } else {
            gpui::transparent_black()
        })
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(13.0))
        .cursor_pointer()
        .text_color(if selected {
            theme::text()
        } else {
            theme::text_muted()
        })
        .hover(|style| style.text_color(theme::text()))
        .focus_visible(move |style| {
            let style = style.bg(theme::accent_soft());
            if crate::appearance::profiles::active().is_v4() {
                return style;
            }
            style.border_color(if selected {
                theme::text()
            } else {
                theme::accent()
            })
        })
}

fn select_tab(
    tab: WorkPanelTab,
    cx: &mut Context<AppModel>,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static {
    cx.listener(move |model, _: &gpui::ClickEvent, window, cx| {
        model.dispatch_ui_command(
            crate::shell_commands::UiCommand::SelectWorkPanelTab(tab),
            "work-panel-tab",
            window,
            cx,
        );
    })
}

fn text_tab(tab: WorkPanelTab, active: WorkPanelTab, cx: &mut Context<AppModel>) -> AnyElement {
    tab_frame(format!("work-tab:{}", tab.id()), tab == active)
        .tooltip(crate::widgets::text_tooltip(tab.tip()))
        .on_click(select_tab(tab, cx))
        .child(tab.label())
        .into_any_element()
}

pub(crate) fn icon_tab(
    tab: WorkPanelTab,
    glyph: Icon,
    active: WorkPanelTab,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let selector = format!("work-tab:{}", tab.id());
    let selected = tab == active;
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .flex_shrink_0()
        .size(px(26.0))
        .rounded(px(theme::RADIUS_BTN))
        .control_corners()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(selected, |button| button.bg(theme::accent_soft()))
        .when(!selected, |button| {
            button.hover(|style| style.bg(theme::surface_hover()))
        })
        .focus_row(theme::accent_soft())
        .tooltip(crate::widgets::text_tooltip(tab.tip()))
        .on_click(select_tab(tab, cx))
        .child(icon(
            glyph,
            px(14.0),
            if selected {
                theme::accent()
            } else {
                theme::text_muted()
            },
        ))
        .into_any_element()
}

/// The tab of an open agent, or its chip while another one is in front.
fn agent_tab_button(
    agent: AgentInspectorTab,
    selected: bool,
    chip: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let key = agent.key.clone();
    let close_key = key.clone();
    let id = key.rsplit(':').next().unwrap_or(&key).to_owned();
    let close_selector = format!("work-tab:agent-close:{key}");
    let selector = format!("work-tab:agent:{key}");
    let frame = if chip {
        let debug = selector.clone();
        div()
            .id(SharedString::from(selector))
            .debug_selector(move || debug.clone())
            .tab_index(0)
            .h(px(24.0))
            .px(px(7.0))
            .rounded(px(theme::RADIUS_BTN))
            .control_corners()
            .border_1()
            .border_color(theme::border())
            .frame()
            .bg(theme::surface_raised())
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(12.0))
            .cursor_pointer()
            .text_color(theme::text_muted())
            .hover(|style| style.text_color(theme::text()))
            .focus_visible(|style| style.border_color(theme::accent()))
    } else {
        tab_frame(selector, selected)
    };
    frame
        .tooltip(crate::widgets::text_tooltip(format!(
            "{} · {}",
            agent.label, agent.role
        )))
        .on_click(cx.listener(move |model, _, window, cx| {
            model.focus_work_panel_agent_tab(&key, window, cx);
        }))
        .child(
            div()
                .flex_shrink_0()
                .size(px(8.0))
                .rounded(px(2.5))
                .bg(crate::pipelines_v4::blocks::role_color(&id)),
        )
        .child(div().max_w(px(84.0)).truncate().child(agent.label))
        .child(
            div()
                .id(SharedString::from(close_selector.clone()))
                .debug_selector(move || close_selector.clone())
                .size(px(16.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .hover(|style| style.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, window, cx| {
                    cx.stop_propagation();
                    model.dispatch_ui_command(
                        crate::shell_commands::UiCommand::CloseAgentInspectorTab(close_key.clone()),
                        "work-panel-tab",
                        window,
                        cx,
                    );
                }))
                .child(icon(Icon::X, px(10.0), theme::text_subtle())),
        )
        .into_any_element()
}

/// The latest runs of the open project, the newest first. A click shows the run everywhere.
pub(crate) fn history_tab(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    use crate::projects_sidebar::{ExecutionPriority, session_time};
    let list = div()
        .id("work-history")
        .debug_selector(|| "work-history".into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .pt(px(6.0))
        .flex()
        .flex_col();
    let project = model.open_project_id(cx).unwrap_or_default();
    let mut runs: Vec<_> = model
        .projects_sidebar
        .projects
        .iter()
        .filter(|entry| entry.project.id == project)
        .flat_map(|entry| &entry.sessions)
        .filter(|session| session.run.is_some())
        .collect();
    runs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    if runs.is_empty() {
        return list
            .child(div().px(px(6.0)).child(note("No run in this project yet.")))
            .into_any_element();
    }
    let shown = crate::pipelines_v4::run_panel::shown_run(model, cx)
        .and_then(|shown| shown.run.map(|run| run.execution_id.clone()));
    let list = list.children(
        runs.into_iter()
            .take(30)
            .map(|session| {
                let priority = ExecutionPriority::from_session(session);
                let selected = shown.as_deref() == Some(session.id.as_str());
                let selector = format!("work-history-item:{}", session.id);
                let (project, kind, id) = (project.clone(), session.kind, session.id.clone());
                let number = session
                    .run
                    .as_ref()
                    .map(|run| run.number)
                    .unwrap_or_default();
                div()
                    .id(SharedString::from(selector.clone()))
                    .child(crate::steady::mark(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .tab_index(0)
                    .min_w_0()
                    .h(px(32.0))
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(13.0))
                    .cursor_pointer()
                    .when(selected, |row| row.bg(theme::accent_soft()))
                    .when(!selected, |row| {
                        row.hover(|style| style.bg(theme::hover_bg()))
                    })
                    .focus_row(theme::accent_soft())
                    .on_click(cx.listener(move |model, _, window, cx| {
                        model.open_sidebar_session(&project, kind, id.clone(), Some(window), cx);
                    }))
                    .child(crate::widgets::state_mark(
                        format!("work-history-mark:{}", session.id),
                        priority.mark(),
                        px(14.0),
                    ))
                    .child(div().min_w_0().truncate().child(session.title.clone()))
                    .when(number > 0, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_color(theme::text_subtle())
                                .child(format!("#{number}")),
                        )
                    })
                    .children(session_time(session, priority).map(|time| {
                        div()
                            .flex_1()
                            .flex()
                            .justify_end()
                            .whitespace_nowrap()
                            .text_size(px(12.0))
                            .text_color(theme::text_muted())
                            .child(time)
                    }))
            })
            .collect::<Vec<_>>(),
    );
    crate::steady::steady("work-history-steady", "history", list).into_any_element()
}

/// The project's tree. It shares the folders' open state with the Workspace explorer: one tree.
pub(crate) fn files_tab(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let (rows, capped, active, has_root) = {
        let workspace = model.workspace.read(cx);
        (
            crate::file_tree::flatten(&workspace.tree, &workspace.folders),
            crate::file_tree::is_capped(&workspace.tree),
            workspace
                .active_relative_path
                .as_ref()
                .map(ToString::to_string),
            workspace.root_path.is_some(),
        )
    };
    let list = div()
        .id("work-files")
        .debug_selector(|| "work-files".into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px_2()
        .pb_2()
        .flex()
        .flex_col();
    if !has_root {
        return list.child(note("No project is open.")).into_any_element();
    }
    if rows.is_empty() {
        return list
            .child(note("This project has no file the editor opens."))
            .into_any_element();
    }
    list.children(
        rows.into_iter()
            .map(|row| file_row(row, active.as_deref(), cx)),
    )
    .when(capped, |list| {
        list.child(crate::widgets::tree_capped_notice())
    })
    .into_any_element()
}

fn file_row(row: TreeRow, active: Option<&str>, cx: &mut Context<AppModel>) -> AnyElement {
    let TreeRow {
        depth,
        name,
        relative_path: path,
        is_dir,
        expanded,
    } = row;
    let selector = format!("work-file:{path}");
    let is_active = !is_dir && active == Some(path.as_str());
    let tip = path.clone();
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .pl(px(4.0 + depth as f32 * 12.0))
        .pr_1()
        .py(px(3.0))
        .rounded_md()
        .card_corners()
        .flex()
        .items_center()
        .text_sm()
        .cursor_pointer()
        .when(is_active, |row| row.bg(theme::accent_soft()))
        .when(!is_active, |row| {
            row.hover(|style| style.bg(theme::hover_bg()))
        })
        .focus_row(theme::accent_soft())
        .tooltip(crate::widgets::text_tooltip(tip))
        .on_click(cx.listener(move |model, _, _, cx| {
            if is_dir {
                model.toggle_workspace_folder(&path, cx);
            } else {
                model.open_workspace_file(path.clone(), cx);
            }
        }))
        .child(crate::widgets::tree_row_label(
            is_dir.then_some(expanded),
            name,
            if is_active {
                theme::accent()
            } else {
                theme::text_muted()
            },
        ))
        .into_any_element()
}

/// Omission of an oversized file also makes a search partial, even below the match limit.
fn search_summary(matches: usize, scanned_files: usize, truncated: bool) -> String {
    format!(
        "{} in {}{}",
        crate::widgets::plural(matches, "result", "results"),
        crate::widgets::plural(scanned_files, "file", "files"),
        if truncated { " · partial results" } else { "" }
    )
}

/// The search field and its results. Enter searches; a result opens its file at the match.
pub(crate) fn search_tab(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(search) = model.work_panel.search.as_ref() else {
        return note("Choose the Search tab to search the project.");
    };
    let shown = search.belongs_to(model.workspace.read(cx).root_path.as_ref());
    let status = if search.searching {
        Some(note("Searching…"))
    } else if let Some(error) = search.error.clone().filter(|_| shown) {
        Some(
            div()
                .px_2()
                .text_xs()
                .text_color(theme::danger())
                .child(error)
                .into_any_element(),
        )
    } else if shown && !search.query.is_empty() {
        Some(note(search_summary(
            search.matches.len(),
            search.scanned_files,
            search.truncated,
        )))
    } else {
        Some(note(
            "Enter searches the text of every file the editor opens.",
        ))
    };
    let results = if shown && !search.searching {
        search
            .matches
            .iter()
            .enumerate()
            .map(|(index, matched)| result_row(index, matched, cx))
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .id("work-search-field")
                .debug_selector(|| "work-search-field".into())
                .px_2()
                .w_full()
                .min_w_0()
                .on_key_down(cx.listener(|model, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() {
                        model.search_work_panel(cx);
                        cx.stop_propagation();
                    }
                }))
                .child(search.input.clone()),
        )
        .children(status)
        .child(
            div()
                .id("work-search-results")
                .debug_selector(|| "work-search-results".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_2()
                .pb_2()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(results),
        )
        .into_any_element()
}

fn result_row(index: usize, matched: &SearchMatch, cx: &mut Context<AppModel>) -> AnyElement {
    let selector = format!("work-result:{index}");
    let path = matched.relative_path.clone();
    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
    let cursor = ikore_editor::TextPosition {
        line: matched.line.saturating_sub(1),
        column: matched.column.saturating_sub(1),
    };
    let tip = format!("{path} · line {}, column {}", matched.line, matched.column);
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_md()
        .card_corners()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .cursor_pointer()
        .hover(|style| style.bg(theme::hover_bg()))
        .focus_row(theme::accent_soft())
        .tooltip(crate::widgets::text_tooltip(tip))
        .on_click(cx.listener(move |model, _, _, cx| {
            model.open_workspace_file_at(path.clone(), Some(cursor), cx);
        }))
        .child(
            div()
                .min_w_0()
                .flex()
                .gap_1()
                .text_xs()
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(theme::text())
                        .child(name),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(theme::text_subtle())
                        .child(format!(":{}", matched.line)),
                ),
        )
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_family(theme::code_font())
                .text_xs()
                .text_color(theme::text_muted())
                .child(matched.line_text.trim().to_string()),
        )
        .into_any_element()
}

impl AppModel {
    /// Keeps focus inside the shell when the panel folds or switches tabs.
    pub(crate) fn observe_work_panel_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.work_panel.focus.get_or_insert_with(|| PanelFocus {
            panel: cx.focus_handle(),
            owned: false,
            _lost: cx.on_focus_lost(window, |model, window, cx| {
                let (collapsed, _) = crate::context_rail::effective_collapsed(model, window, cx);
                let Some(focus) = model.work_panel.focus.as_mut() else {
                    return;
                };
                if std::mem::take(&mut focus.owned) {
                    if collapsed {
                        model.shell_focus.focus(window);
                    } else {
                        focus.panel.focus(window);
                    }
                }
            }),
        });
        focus.owned = focus.panel.contains_focused(window, cx);
    }

    /// The developer picks a tab. Search takes the focus, so typing goes to its field.
    pub(crate) fn select_work_panel_tab(
        &mut self,
        tab: WorkPanelTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self.work_panel.tab != tab;
        self.work_panel.tab = tab;
        if tab == WorkPanelTab::Search {
            let input = self.ensure_work_search(cx);
            input.read(cx).focus_handle(cx).focus(window);
        }
        if changed {
            self.schedule_session_persistence(cx);
        }
        cx.notify();
    }

    /// Opens or focuses an accumulated agent inspector tab inside the right panel (`N174`).
    pub(crate) fn open_work_panel_agent_tab(
        &mut self,
        key: String,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entry = AgentInspectorTab {
            key,
            label: label.clone(),
            role: label,
            status: "Ready".into(),
            model: "Validated default".into(),
            summary: "Click Go to Pipelines to edit this agent's prompts, skills, or model route."
                .into(),
        };
        self.work_panel.open_agent_tab(entry);
        if self.active_view() == AppView::Home {
            self.select_view(AppView::Agents, cx);
        }
        if self.make_room_for_work_panel(window, cx) && self.context_rail_collapsed(cx) {
            self.set_context_rail_collapsed(false, cx);
        }
        cx.notify();
    }

    pub(crate) fn focus_work_panel_agent_tab(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.work_panel.agent_tabs.iter().any(|t| t.key == key) {
            self.work_panel.active_agent_tab = Some(key.to_string());
            self.work_panel.tab = WorkPanelTab::Agent;
            if let Some(rest) = key.strip_prefix("v4:")
                && let Some((pid, aid)) = rest.rsplit_once(':')
            {
                self.open_v4_agent_inspector(pid.to_string(), aid.to_string(), Some(window), cx);
                return;
            }
            cx.notify();
        }
    }

    pub(crate) fn close_work_panel_agent_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(rest) = key.strip_prefix("v4:")
            && let Some((pid, aid)) = rest.rsplit_once(':')
            && self
                .pipelines_v4
                .instructions_editor
                .as_ref()
                .is_some_and(|ed| ed.pipeline_id == pid && ed.agent_id == aid)
        {
            self.cancel_active_live_node_edit();
            self.pipelines_v4.instructions_editor = None;
        }
        self.work_panel.close_agent_tab(key);
        cx.notify();
    }

    /// Opens the panel on `tab`. The panel of the Home has other tabs, so it goes to Workspace first;
    /// a window too narrow for the panel says so instead.
    /// The panel and the projects do not fit side by side in a small window: what the developer
    /// asked for last stays. False when the window is too narrow for the panel alone.
    pub(crate) fn make_room_for_work_panel(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (_, forced) = crate::context_rail::effective_collapsed(self, window, cx);
        if !forced {
            return true;
        }
        if window.viewport_size().width < crate::sizing::CONTEXT_RAIL_AUTO_COLLAPSE_BELOW {
            return false;
        }
        self.projects_sidebar.user_toggled = true;
        self.projects_sidebar.open = false;
        cx.notify();
        true
    }

    /// Shows or hides the panel. In a small window where the projects take its place, showing it
    /// closes them.
    pub(crate) fn toggle_work_panel(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (_, forced) = crate::context_rail::effective_collapsed(self, window, cx);
        if forced && self.make_room_for_work_panel(window, cx) {
            self.set_context_rail_collapsed(false, cx);
        } else {
            self.toggle_context_rail(cx);
        }
    }

    pub(crate) fn open_work_panel_tab(
        &mut self,
        tab: WorkPanelTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.active_view(), AppView::Home | AppView::Workspace) {
            // The Workspace finds in every file with `#` on its top line, and its tree is the
            // files; the run and its history live with the pipelines.
            match tab {
                WorkPanelTab::Search => {
                    self.select_view(AppView::Workspace, cx);
                    self.work_panel.tab = tab;
                    let input = self.ws_search_input(cx);
                    input.update(cx, |input, cx| input.set_value("#", cx));
                    gpui::Focusable::focus_handle(input.read(cx), cx).focus(window);
                    cx.notify();
                    return;
                }
                WorkPanelTab::Files => {
                    self.select_view(AppView::Workspace, cx);
                    self.work_panel.tab = tab;
                    if let Some(key) = self.workspace_v4.current.clone() {
                        self.ws_reveal(&key, cx);
                    }
                    cx.notify();
                    return;
                }
                _ => self.select_view(AppView::Agents, cx),
            }
        }
        if !self.make_room_for_work_panel(window, cx) {
            self.push_header_notice(
                crate::session::HeaderNoticeKind::Notice,
                format!(
                    "Widen the window to at least {} px to open the work panel.",
                    f32::from(crate::sizing::CONTEXT_RAIL_AUTO_COLLAPSE_BELOW)
                ),
                cx,
            );
            return;
        }
        if self.context_rail_collapsed(cx) {
            self.set_context_rail_collapsed(false, cx);
        }
        self.select_work_panel_tab(tab, window, cx);
    }

    fn ensure_work_search(&mut self, cx: &mut Context<Self>) -> Entity<NativeTextInput> {
        if let Some(input) = self.work_panel.search_input() {
            return input;
        }
        let input = cx.new(|cx| NativeTextInput::new(SEARCH_PLACEHOLDER, cx));
        self.work_panel.search = Some(WorkSearch {
            input: input.clone(),
            root: None,
            query: String::new(),
            matches: Vec::new(),
            scanned_files: 0,
            truncated: false,
            searching: false,
            error: None,
            task: None,
        });
        input
    }

    /// Searches the open project for the field's text. An empty field clears the results.
    pub(crate) fn search_work_panel(&mut self, cx: &mut Context<Self>) {
        let root = self.workspace.read(cx).root_path.clone();
        let backend = self.vault_backend.clone();
        let Some(search) = self.work_panel.search.as_mut() else {
            return;
        };
        let query = search.input.read(cx).value().trim().to_owned();
        search.task = None;
        search.searching = false;
        search.error = None;
        search.matches.clear();
        search.scanned_files = 0;
        search.truncated = false;
        search.query.clone_from(&query);
        search.root = root;
        if query.is_empty() {
            cx.notify();
            return;
        }
        let Some(backend) = backend else {
            search.error = Some("Search is not available without a project.".into());
            cx.notify();
            return;
        };
        search.searching = true;
        let request = SearchWorkspaceTextRequest {
            query,
            mode: SearchMode::Substring,
            case_sensitive: false,
            max_results: MAX_RESULTS,
        };
        search.task = Some(cx.spawn(async move |this, cx| {
            let result = backend.search(request).await;
            let _ = this.update(cx, |model, cx| {
                if let Some(search) = model.work_panel.search.as_mut() {
                    search.searching = false;
                    match result {
                        Ok(response) => {
                            search.matches = response.matches;
                            search.scanned_files = response.scanned_files;
                            search.truncated = response.truncated;
                        }
                        Err(error) => search.error = Some(error.into()),
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Arc, Mutex};

    use gpui::TestAppContext;
    use ikore_core::workspace_service::{
        FileNode, GetWorkspaceVaultIndexResponse, RenameWorkspaceNoteRequest,
        RenameWorkspaceNoteResponse, SearchWorkspaceTextResponse,
    };

    use super::*;
    use crate::vault::{VaultBackend, VaultFuture};

    #[test]
    fn legacy_run_and_general_tab_ids_fallback_cleanly_to_execution_n181() {
        assert_eq!(
            WorkPanelTab::from_id("execution"),
            Some(WorkPanelTab::Execution)
        );
        assert_eq!(
            WorkPanelTab::from_id("general"),
            Some(WorkPanelTab::Execution)
        );
        assert_eq!(WorkPanelTab::from_id("run"), Some(WorkPanelTab::Execution));
        assert_eq!(
            WorkPanelTab::from_id("history"),
            Some(WorkPanelTab::History)
        );
        assert_eq!(WorkPanelTab::from_id("files"), Some(WorkPanelTab::Files));
        assert_eq!(WorkPanelTab::from_id("search"), Some(WorkPanelTab::Search));
        assert_eq!(WorkPanelTab::from_id("diff"), None);
        assert_eq!(WorkPanelTab::from_id("unknown"), None);
    }

    #[test]
    fn agent_tabs_accumulate_without_closing_earlier_ones_n174() {
        let mut panel = WorkPanel::default();
        panel.open_agent_tab(AgentInspectorTab {
            key: "a1".into(),
            label: "Architect".into(),
            role: "Architect".into(),
            status: "Running".into(),
            model: "claude".into(),
            summary: "Designing".into(),
        });
        panel.open_agent_tab(AgentInspectorTab {
            key: "a2".into(),
            label: "Reviewer".into(),
            role: "Reviewer".into(),
            status: "Idle".into(),
            model: "codex".into(),
            summary: "Checking".into(),
        });
        assert_eq!(panel.agent_tabs.len(), 2);
        assert_eq!(panel.active_agent_tab.as_deref(), Some("a2"));
        assert_eq!(panel.tab, WorkPanelTab::Agent);

        panel.close_agent_tab("a2");
        assert_eq!(panel.agent_tabs.len(), 1);
        assert_eq!(panel.active_agent_tab.as_deref(), Some("a1"));
        assert_eq!(panel.tab, WorkPanelTab::Agent);

        panel.close_agent_tab("a1");
        assert!(panel.agent_tabs.is_empty());
        assert_eq!(panel.tab, WorkPanelTab::Execution);
    }

    #[test]
    fn partial_search_results_do_not_claim_the_match_limit_was_reached() {
        assert_eq!(
            search_summary(1, 1, true),
            "1 result in 1 file · partial results"
        );
        assert_eq!(
            search_summary(0, 0, true),
            "0 results in 0 files · partial results"
        );
        assert_eq!(
            search_summary(MAX_RESULTS, 7, true),
            "100 results in 7 files · partial results"
        );
        assert_eq!(search_summary(1, 1, false), "1 result in 1 file");
    }

    #[derive(Default)]
    pub(crate) struct SearchOnly {
        pub(crate) queries: Mutex<Vec<(String, usize)>>,
    }

    impl VaultBackend for SearchOnly {
        fn tree(&self) -> VaultFuture<Vec<FileNode>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn index(&self, _: bool) -> VaultFuture<GetWorkspaceVaultIndexResponse> {
            Box::pin(async { Err("not used".to_string()) })
        }

        fn search(
            &self,
            request: SearchWorkspaceTextRequest,
        ) -> VaultFuture<SearchWorkspaceTextResponse> {
            self.queries
                .lock()
                .unwrap()
                .push((request.query.clone(), request.max_results));
            let matches = request
                .query
                .split_whitespace()
                .enumerate()
                .map(|(index, word)| SearchMatch {
                    relative_path: format!("src/{word}.rs"),
                    line: index + 3,
                    column: 5,
                    line_text: format!("    let {word} = 1;"),
                })
                .collect();
            Box::pin(async move {
                Ok(SearchWorkspaceTextResponse {
                    matches,
                    truncated: false,
                    scanned_files: 7,
                })
            })
        }

        fn read(&self, _: String) -> VaultFuture<String> {
            Box::pin(async { Err("not used".to_string()) })
        }

        fn rename(
            &self,
            _: RenameWorkspaceNoteRequest,
        ) -> VaultFuture<RenameWorkspaceNoteResponse> {
            Box::pin(async { Err("not used".to_string()) })
        }
    }

    #[gpui::test]
    fn the_search_tab_searches_the_open_project_and_not_another_one(cx: &mut TestAppContext) {
        let backend = Arc::new(SearchOnly::default());
        let model = cx.new(|cx| {
            let mut model = AppModel::new_for_test(cx);
            model.vault_backend = Some(backend.clone());
            model.workspace.update(cx, |workspace, _| {
                workspace.root_path = Some("C:/work/one".into());
            });
            model
        });
        model.update(cx, |model, cx| {
            let input = model.ensure_work_search(cx);
            input.update(cx, |input, cx| input.set_value("  alpha beta ", cx));
            model.search_work_panel(cx);
            assert!(model.work_panel.search.as_ref().unwrap().searching);
        });
        cx.run_until_parked();
        assert_eq!(
            *backend.queries.lock().unwrap(),
            vec![("alpha beta".to_string(), MAX_RESULTS)]
        );
        model.read_with(cx, |model, _| {
            let search = model.work_panel.search.as_ref().unwrap();
            assert!(!search.searching);
            assert_eq!(search.query, "alpha beta");
            assert_eq!(search.scanned_files, 7);
            let paths: Vec<_> = search
                .matches
                .iter()
                .map(|matched| matched.relative_path.as_str())
                .collect();
            assert_eq!(paths, ["src/alpha.rs", "src/beta.rs"]);
            assert!(search.belongs_to(Some(&"C:/work/one".into())));
            assert!(!search.belongs_to(Some(&"C:/work/two".into())));
            assert!(!search.belongs_to(None));
        });

        model.update(cx, |model, cx| {
            let input = model.work_panel.search_input().unwrap();
            input.update(cx, |input, cx| input.set_value("   ", cx));
            model.search_work_panel(cx);
        });
        cx.run_until_parked();
        assert_eq!(backend.queries.lock().unwrap().len(), 1);
        model.read_with(cx, |model, _| {
            let search = model.work_panel.search.as_ref().unwrap();
            assert!(search.matches.is_empty() && search.query.is_empty());
        });
    }
}
