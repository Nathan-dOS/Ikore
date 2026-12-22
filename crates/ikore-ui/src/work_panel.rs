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

use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, KeyDownEvent,
    SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use ikore_core::workspace_service::{SearchMatch, SearchMode, SearchWorkspaceTextRequest};

use crate::app_model::{AppModel, AppView};
use crate::file_tree::TreeRow;
use crate::icons::Icon;
use crate::shell_commands::UiCommand;
use crate::text_input::NativeTextInput;
use crate::theme;
use crate::widgets::{ButtonVariant, btn, icon, info_tip};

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
    /// Core tabs in strip order (Agent tabs are rendered dynamically between History and Files;
    /// Diff stays last while open).
    pub(crate) const CORE: [Self; 4] = [Self::Execution, Self::History, Self::Files, Self::Search];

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
                "Next step, active execution state, waiting decisions, and runtime health"
            }
            Self::History => "Recent executions and milestones for this project",
            Self::Agent => "Selected agent configuration, status, and quick jumps",
            Self::Files => "The files of the open project. A file opens in Workspace.",
            Self::Search => "Text search over every file the editor opens",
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

/// The right-panel tab strip: Execution, History, accumulated Agent tabs (`N174`), Files, Search,
/// and transient Diff.
pub(crate) fn tab_strip(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let active = model.work_panel.tab;
    let active_agent_key = model.work_panel.active_agent_tab.clone();
    let has_diff = model.work_panel.diff.is_some();
    let agent_tabs = model.work_panel.agent_tabs.clone();
    let total_tabs = WorkPanelTab::CORE.len() + agent_tabs.len() + usize::from(has_diff);
    let padding = if total_tabs > 4 { px(5.0) } else { px(7.0) };

    let mut row = div()
        .id("work-panel-tabs")
        .debug_selector(|| "work-panel-tabs".into())
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(2.0));

    for tab in [WorkPanelTab::Execution, WorkPanelTab::History] {
        row = row.child(core_tab_button(tab, active == tab, padding, cx));
    }

    for agent_tab in agent_tabs {
        let key = agent_tab.key.clone();
        let close_key = key.clone();
        let selected = active == WorkPanelTab::Agent && active_agent_key.as_deref() == Some(&key);
        let selector = format!("work-tab:agent:{key}");
        let close_selector = format!("work-tab:agent-close:{key}");
        let label = agent_tab.label.clone();
        row = row.child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(4.0))
                .pl(padding)
                .pr(px(4.0))
                .py(px(3.0))
                .rounded_md()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .text_color(if selected {
                    theme::text()
                } else {
                    theme::text_subtle()
                })
                .when(selected, |t| t.bg(theme::surface_hover()))
                .when(!selected, |t| t.hover(|s| s.bg(theme::hover_bg())))
                .focus_visible(|s| s.bg(theme::accent_soft()))
                .tooltip(crate::widgets::text_tooltip(format!(
                    "Inspect agent {label}"
                )))
                .on_click(cx.listener(move |model, _, window, cx| {
                    model.focus_work_panel_agent_tab(&key, window, cx);
                }))
                .child(icon(
                    Icon::Bot,
                    px(11.0),
                    if selected {
                        theme::accent()
                    } else {
                        theme::text_subtle()
                    },
                ))
                .child(div().max_w(px(76.0)).truncate().child(label))
                .child(
                    div()
                        .id(SharedString::from(close_selector.clone()))
                        .debug_selector(move || close_selector.clone())
                        .px(px(2.0))
                        .rounded_sm()
                        .text_color(theme::text_subtle())
                        .hover(|s| s.text_color(theme::text()).bg(theme::surface_raised()))
                        .on_click(cx.listener(move |model, _, window, cx| {
                            cx.stop_propagation();
                            model.dispatch_ui_command(
                                crate::shell_commands::UiCommand::CloseAgentInspectorTab(
                                    close_key.clone(),
                                ),
                                "work-panel-tab",
                                window,
                                cx,
                            );
                        }))
                        .child("×"),
                ),
        );
    }

    for tab in [WorkPanelTab::Files, WorkPanelTab::Search] {
        row = row.child(core_tab_button(tab, active == tab, padding, cx));
    }

    if has_diff {
        row = row.child(core_tab_button(
            WorkPanelTab::Diff,
            active == WorkPanelTab::Diff,
            padding,
            cx,
        ));
    }

    row.into_any_element()
}

fn core_tab_button(
    tab: WorkPanelTab,
    selected: bool,
    padding: gpui::Pixels,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let selector = format!("work-tab:{}", tab.id());
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .flex_shrink_0()
        .px(padding)
        .py(px(3.0))
        .rounded_md()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .text_color(if selected {
            theme::text()
        } else {
            theme::text_subtle()
        })
        .when(selected, |t| t.bg(theme::surface_hover()))
        .when(!selected, |t| t.hover(|style| style.bg(theme::hover_bg())))
        .focus_visible(|style| style.bg(theme::accent_soft()))
        .tooltip(crate::widgets::text_tooltip(tab.tip()))
        .on_click(cx.listener(move |model, _, window, cx| {
            model.dispatch_ui_command(
                crate::shell_commands::UiCommand::SelectWorkPanelTab(tab),
                "work-panel-tab",
                window,
                cx,
            );
        }))
        .child(tab.label())
        .into_any_element()
}

/// History tab: recent executions and activity milestones for the current project.
pub(crate) fn history_tab(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let pulsations = model.pulsations.read(cx);
    let active_id = pulsations.active_id();
    let project_id = model
        .workspace
        .read(cx)
        .project_id
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_default();
    let runs: Vec<(String, String, String, gpui::Rgba)> = pulsations
        .pulsations
        .iter()
        .take(20)
        .map(|p| {
            let name = if p.feature_name.trim().is_empty() {
                p.id.clone()
            } else {
                p.feature_name.clone()
            };
            let color = match p.status {
                ikore_core::persistence_service::PulsationStatus::Checkpoint => theme::needs(),
                ikore_core::persistence_service::PulsationStatus::Failed => theme::danger(),
                ikore_core::persistence_service::PulsationStatus::Running
                | ikore_core::persistence_service::PulsationStatus::Planning => theme::running(),
                ikore_core::persistence_service::PulsationStatus::Done => theme::success(),
                ikore_core::persistence_service::PulsationStatus::Idle => theme::gray(),
            };
            (p.id.clone(), name, format!("{:?}", p.status), color)
        })
        .collect();

    let mut list = div()
        .id("work-history")
        .debug_selector(|| "work-history".into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px_2()
        .pb_2()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .px_1()
                .py_1()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_subtle())
                        .child("EXECUTION HISTORY"),
                )
                .child(info_tip(
                    "work-history-tip",
                    "Chronological executions in this project. Selecting one synchronizes the canvas, right panel, and dock.",
                )),
        );

    if runs.is_empty() {
        list = list.child(note("No execution history recorded yet."));
    } else {
        for (id, title, status_label, color) in runs {
            let is_active = active_id.as_deref() == Some(id.as_str());
            let row_sel = format!("work-history-item:{id}");
            let select_id = id.clone();
            let select_project = project_id.clone();
            list = list.child(
                div()
                    .id(SharedString::from(row_sel.clone()))
                    .debug_selector(move || row_sel.clone())
                    .tab_index(0)
                    .px_2()
                    .py(px(6.0))
                    .rounded_md()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .when(is_active, |r| r.bg(theme::accent_soft()))
                    .when(!is_active, |r| r.hover(|s| s.bg(theme::hover_bg())))
                    .on_click(cx.listener(move |model, _, window, cx| {
                        model.dispatch_ui_command(
                            UiCommand::SelectExecution {
                                project_id: select_project.clone(),
                                execution_id: select_id.clone(),
                            },
                            "work-panel-history",
                            window,
                            cx,
                        );
                    }))
                    .child(crate::widgets::status_dot(color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::text())
                                    .truncate()
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_subtle())
                                    .child(status_label),
                            ),
                    ),
            );
        }
    }

    list.into_any_element()
}

/// Agent inspector tab body (`N174`, `Subcamada-4B` §4.1): shows the active accumulated agent's
/// identity, Host Guarantees (`G`) vs Prompt Requests (`P`), incoming visible/hidden context,
/// multiline `Instructions` editor with UTF-8 byte validation, and the personal Skills Chest.
pub(crate) fn agent_tab(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(agent) = model.work_panel.active_agent().cloned() else {
        return div()
            .id("work-agent-empty")
            .flex_1()
            .p_3()
            .child(note("Select an agent to inspect it in this panel."))
            .into_any_element();
    };

    let close_key = agent.key.clone();
    let v4_binding = agent
        .key
        .strip_prefix("v4:")
        .and_then(|rest| rest.rsplit_once(':'))
        .map(|(p, a)| (p.to_string(), a.to_string()));

    let active_editor_matches = v4_binding.as_ref().is_some_and(|(pid, aid)| {
        model
            .pipelines_v4
            .instructions_editor
            .as_ref()
            .is_some_and(|ed| ed.pipeline_id == *pid && ed.agent_id == *aid)
    });

    let mut panel = div()
        .id("work-agent-inspector")
        .debug_selector(|| "work-agent-inspector".into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px_3()
        .pb_3()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(Icon::Bot, px(16.0), theme::accent()))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text())
                                .truncate()
                                .child(agent.label.clone()),
                        ),
                )
                .child(info_tip(
                    "work-agent-tab-tip",
                    "Agent tabs accumulate as you click additional agents so you can compare them without losing context.",
                )),
        )
        .child(
            div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .flex()
                .flex_col()
                .gap_1()
                .child(kv_line("Agent ID", &agent.role))
                .child(kv_line("Status", &agent.status))
                .child(kv_line("Model", &agent.model)),
        );

    // Enrich with full Level-3 v4 inspector when inspecting a pipeline agent (`4B` §4.1).
    if let Some((pid, aid)) = v4_binding.clone()
        && let Some(tile) = model.pipelines_v4.tile(&pid)
        && let Some(file) = tile.file.as_ref()
        && let Some(block) = file.agents.iter().find(|b| b.id.as_str() == aid)
    {
        let rt = tile.node_runtime.get(&aid);
        let inputs = crate::pipelines_v4::agent_input_sources(file, &aid);
        let guarantees = rt
            .map(|r| r.guaranteed_rules.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                let mut list = Vec::new();
                if block.permissions.write_files.folders.is_empty() {
                    list.push("Read-only workspace (host-enforced)".into());
                } else {
                    list.push(format!(
                        "Write scope: {}",
                        block.permissions.write_files.folders.join(", ")
                    ));
                }
                list.push("Git commit & push blocked (host-owned)".into());
                list
            });

        // Host Guarantees (G) vs Prompt Requests (P) (`N53`).
        panel = panel.child(
            div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::success())
                        .child("G · Host guarantees"),
                )
                .children(guarantees.into_iter().map(|rule| {
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(format!("• {rule}"))
                })),
        );

        // Incoming Inputs & Artifacts separated from fixed Instructions (`4B` §4.1).
        if !inputs.is_empty() {
            panel = panel.child(
                div()
                    .id("work-agent-incoming-inputs")
                    .debug_selector(|| "work-agent-incoming-inputs".into())
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::surface())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text())
                                    .child("Incoming context (per run)"),
                            )
                            .child(info_tip(
                                "work-agent-inputs-tip",
                                "Dynamic inputs and artifacts arrive per execution. Keep case-specific data out of Instructions.",
                            )),
                    )
                    .children(inputs.into_iter().map(|src| {
                        div()
                            .py(px(2.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .text_xs()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(theme::FONT_MONO)
                                            .text_color(if src.visible {
                                                theme::text()
                                            } else {
                                                theme::text_subtle()
                                            })
                                            .child(format!(
                                                "{} → {}",
                                                src.source_label, src.artifact_name
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(10.0))
                                            .text_color(if src.visible {
                                                theme::success()
                                            } else {
                                                theme::warning()
                                            })
                                            .child(if src.visible { "visible" } else { "hidden" }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme::text_subtle())
                                    .child(src.note),
                            )
                    })),
            );
        }

        // Multiline `Instructions` editor + personal Skills Chest (`Subcamada-4B` §4.1).
        if active_editor_matches && let Some(ed) = model.pipelines_v4.instructions_editor.as_ref() {
            let draft_text = ed.input.read(cx).value().to_string();
            let has_sel = ed.input.read(cx).has_selection();
            let dirty = draft_text != ed.original_text;
            let can_undo = !ed.undo_stack.is_empty();
            let size_check = if let Some((cached_text, cached)) = ed.cached_size_check.as_ref()
                && cached_text == &draft_text
            {
                cached.clone()
            } else {
                crate::pipelines_v4::check_instructions_utf8_limits(&draft_text, Some(file), &aid)
            };
            let live_scope_label = ed.live_edit_scope.as_ref().map(|scope| match scope {
                ikore_core::pipeline_files::NodeEditStart::ThisExecution => {
                    ("Live edit · applies to this execution", theme::accent())
                }
                ikore_core::pipeline_files::NodeEditStart::OnlyOnRerun { running: true } => (
                    "Agent is already running · saved edit applies on re-run",
                    theme::warning(),
                ),
                ikore_core::pipeline_files::NodeEditStart::OnlyOnRerun { running: false } => (
                    "Step already finished · saved edit applies on re-run",
                    theme::text_muted(),
                ),
                ikore_core::pipeline_files::NodeEditStart::Refused { .. } => {
                    ("Live edit unavailable for this step", theme::danger())
                }
            });
            let can_begin_live_edit = model.core.is_some()
                && matches!(
                    &model.pipelines_v4.zoom,
                    crate::pipelines_v4::PipelinesZoom::InsidePipeline {
                        pipeline_id: zpid,
                        execution_id: Some(_),
                    } if zpid == &pid
                )
                && ed.live_edit_scope.is_none();
            let has_live_edit = ed.live_edit_execution_id.is_some();
            let feedback = ed.feedback.clone();
            let save_skill_open = ed.save_skill_open;
            let skills_drawer_open = ed.skills_drawer_open;
            let confirm_del_id = ed.confirm_delete_skill_id.clone();
            let skill_query = ed.skill_search_input.read(cx).value().to_string();
            let matched_skills: Vec<crate::pipelines_v4::PersonalSkill> = model
                .pipelines_v4
                .skills_chest
                .search(&skill_query)
                .into_iter()
                .cloned()
                .collect();
            let total_skills = model.pipelines_v4.skills_chest.skills.len();
            let over_limit = size_check.error.is_some();

            panel = panel.child(
                div()
                    .id("work-agent-instructions-section")
                    .debug_selector(|| "work-agent-instructions-section".into())
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(if over_limit {
                        theme::danger()
                    } else {
                        theme::border()
                    })
                    .bg(theme::surface())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text())
                                    .child("P · Instructions")
                                    .child(info_tip(
                                        "work-agent-instructions-tip",
                                        "Write this step's fixed methodology once. Dynamic case reports arrive per execution and are never overwritten here.",
                                    )),
                            )
                            .child(
                                div()
                                    .font_family(theme::FONT_MONO)
                                    .text_size(px(10.0))
                                    .text_color(if over_limit {
                                        theme::danger()
                                    } else {
                                        theme::text_subtle()
                                    })
                                    .child(format!(
                                        "{}/{} B · YAML {}/{} KiB",
                                        size_check.instructions_bytes,
                                        size_check.max_instructions_bytes,
                                        size_check.full_yaml_bytes.div_ceil(1024),
                                        size_check.max_yaml_bytes / 1024
                                    )),
                            ),
                    )
                    .when_some(live_scope_label, |sec, (msg, col)| {
                        sec.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1()
                                .child(div().text_size(px(10.0)).text_color(col).child(msg))
                                .when(has_live_edit, |row| {
                                    row.child(btn(
                                        "work-agent-cancel-live-edit",
                                        "Release live lock",
                                        ButtonVariant::Ghost,
                                        true,
                                        cx,
                                        |model, cx| model.cancel_live_node_edit_v4(cx),
                                    ))
                                }),
                        )
                    })
                    .when(can_begin_live_edit, |sec| {
                        sec.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_1()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(10.0))
                                        .text_color(theme::text_subtle())
                                        .child("Live run open · edit definition or lock step"),
                                )
                                .child(btn(
                                    "work-agent-begin-live-edit",
                                    "Edit for run",
                                    ButtonVariant::Ghost,
                                    true,
                                    cx,
                                    |model, cx| model.begin_live_node_edit_v4(cx),
                                )),
                        )
                    })
                    .child(
                        div()
                            .id("work-agent-instructions-input")
                            .debug_selector(|| "work-agent-instructions-input".into())
                            .child(ed.input.clone()),
                    )
                    .when_some(size_check.error, |sec, err| {
                        sec.child(
                            div()
                                .id("work-agent-instructions-limit-err")
                                .debug_selector(|| "work-agent-instructions-limit-err".into())
                                .text_xs()
                                .text_color(theme::danger())
                                .child(err),
                        )
                    })
                    .when_some(feedback, |sec, (msg, is_err)| {
                        sec.child(
                            div()
                                .id("work-agent-instructions-feedback")
                                .debug_selector(|| "work-agent-instructions-feedback".into())
                                .text_xs()
                                .text_color(if is_err {
                                    theme::danger()
                                } else {
                                    theme::success()
                                })
                                .child(msg),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(btn(
                                        "work-agent-skills-toggle",
                                        if total_skills > 0 {
                                            format!("Skills ({total_skills})")
                                        } else {
                                            "Skills".to_string()
                                        },
                                        ButtonVariant::Ghost,
                                        true,
                                        cx,
                                        |model, cx| {
                                            if let Some(e) =
                                                model.pipelines_v4.instructions_editor.as_mut()
                                            {
                                                e.skills_drawer_open = !e.skills_drawer_open;
                                                e.save_skill_open = false;
                                            }
                                            cx.notify();
                                        },
                                    ))
                                    .child(btn(
                                        "work-agent-save-skill-toggle",
                                        "Save as skill",
                                        ButtonVariant::Ghost,
                                        true,
                                        cx,
                                        |model, cx| {
                                            if let Some(e) =
                                                model.pipelines_v4.instructions_editor.as_mut()
                                            {
                                                e.save_skill_open = !e.save_skill_open;
                                                e.skills_drawer_open = false;
                                            }
                                            cx.notify();
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(can_undo, |r| {
                                        r.child(btn(
                                            "work-agent-instructions-undo",
                                            "Undo",
                                            ButtonVariant::Ghost,
                                            true,
                                            cx,
                                            |model, cx| {
                                                let _ = model.undo_instructions_v4(cx);
                                            },
                                        ))
                                    })
                                    .child(btn(
                                        "work-agent-instructions-cancel",
                                        "Cancel",
                                        ButtonVariant::Secondary,
                                        dirty,
                                        cx,
                                        |model, cx| model.cancel_instructions_v4(cx),
                                    ))
                                    .child(btn(
                                        "work-agent-instructions-save",
                                        "Save",
                                        ButtonVariant::Primary,
                                        dirty && !over_limit,
                                        cx,
                                        |model, cx| {
                                            let _ = model.save_v4_agent_instructions(false, cx);
                                        },
                                    )),
                            ),
                    )
                    // Inline "Save as skill" drawer (`Subcamada-4B` §4.1).
                    .when(save_skill_open, |sec| {
                        sec.child(
                            div()
                                .id("work-agent-save-skill-box")
                                .debug_selector(|| "work-agent-save-skill-box".into())
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(theme::border())
                                .bg(theme::surface_raised())
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(if has_sel {
                                            "Saves your selected text to your personal local Skills Chest (never committed to repo)."
                                        } else {
                                            "Saves the full Instructions text to your personal local Skills Chest (never committed to repo)."
                                        }),
                                )
                                .child(ed.skill_name_input.clone())
                                .child(
                                    div()
                                        .flex()
                                        .justify_end()
                                        .gap_1()
                                        .child(btn(
                                            "work-agent-save-skill-confirm",
                                            "Save to chest",
                                            ButtonVariant::Primary,
                                            true,
                                            cx,
                                            |model, cx| {
                                                let _ = model.save_skill_from_instructions_v4(cx);
                                            },
                                        )),
                                ),
                        )
                    })
                    // Inline personal Skills Chest drawer (`Subcamada-4B` §4.1).
                    .when(skills_drawer_open, |sec| {
                        sec.child(
                            div()
                                .id("work-agent-skills-drawer")
                                .debug_selector(|| "work-agent-skills-drawer".into())
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(theme::border())
                                .bg(theme::surface_raised())
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_subtle())
                                        .child("Personal local chest · inserted as editable copy · never sent to models automatically."),
                                )
                                .child(ed.skill_search_input.clone())
                                .when(matched_skills.is_empty(), |box_el| {
                                    box_el.child(note(
                                        "No saved skills yet. Select text and click Save as skill to build your chest.",
                                    ))
                                })
                                .children(matched_skills.into_iter().map(|skill| {
                                    let insert_id = skill.id.clone();
                                    let edit_id = skill.id.clone();
                                    let edit_name = skill.name.clone();
                                    let edit_body = skill.body.clone();
                                    let save_edit_id = skill.id.clone();
                                    let del_req_id = skill.id.clone();
                                    let del_confirm_id = skill.id.clone();
                                    let is_editing = ed.editing_skill_id.as_deref() == Some(skill.id.as_str());
                                    let is_confirming_del =
                                        confirm_del_id.as_deref() == Some(skill.id.as_str());
                                    let row_sel = format!("skills-chest-row:{}", skill.id);
                                    let preview_lines: Vec<String> = skill
                                        .body
                                        .lines()
                                        .take(4)
                                        .map(ToString::to_string)
                                        .collect();
                                    div()
                                        .id(SharedString::from(row_sel.clone()))
                                        .debug_selector(move || row_sel.clone())
                                        .p_2()
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(if is_confirming_del {
                                            theme::danger()
                                        } else {
                                            theme::border()
                                        })
                                        .bg(theme::surface())
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme::text())
                                                        .truncate()
                                                        .child(skill.name),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(btn(
                                                            format!("skill-insert:{}", skill.id),
                                                            if has_sel { "Replace" } else { "Insert" },
                                                            ButtonVariant::Secondary,
                                                            true,
                                                            cx,
                                                            move |model, cx| {
                                                                let _ = model
                                                                    .insert_skill_into_instructions_v4(
                                                                        &insert_id, cx,
                                                                    );
                                                            },
                                                        ))
                                                        .child(btn(
                                                            format!("skill-edit:{}", skill.id),
                                                            if is_editing { "Done" } else { "Edit" },
                                                            ButtonVariant::Ghost,
                                                            true,
                                                            cx,
                                                            move |model, cx| {
                                                                if is_editing {
                                                                    if let Some((n, b)) = model
                                                                        .pipelines_v4
                                                                        .instructions_editor
                                                                        .as_ref()
                                                                        .map(|e| {
                                                                            (
                                                                                e.edit_skill_name_input
                                                                                    .read(cx)
                                                                                    .value()
                                                                                    .to_string(),
                                                                                e.editing_skill_body
                                                                                    .read(cx)
                                                                                    .value()
                                                                                    .to_string(),
                                                                            )
                                                                        })
                                                                    {
                                                                        let _ = model.rename_skill_v4(&save_edit_id, n, cx);
                                                                        let _ = model.edit_skill_body_v4(&save_edit_id, b, cx);
                                                                    }
                                                                    if let Some(e) = model
                                                                        .pipelines_v4
                                                                        .instructions_editor
                                                                        .as_mut()
                                                                    {
                                                                        e.editing_skill_id = None;
                                                                    }
                                                                } else if let Some(e) = model
                                                                    .pipelines_v4
                                                                    .instructions_editor
                                                                    .as_mut()
                                                                {
                                                                    e.editing_skill_id = Some(edit_id.clone());
                                                                    e.confirm_delete_skill_id = None;
                                                                    e.edit_skill_name_input.update(cx, |inp, cx| {
                                                                        inp.set_value(edit_name.clone(), cx);
                                                                    });
                                                                    e.editing_skill_body.update(cx, |inp, cx| {
                                                                        inp.set_value(edit_body.clone(), cx);
                                                                    });
                                                                }
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(btn(
                                                            format!("skill-delete:{}", skill.id),
                                                            "Delete",
                                                            ButtonVariant::Ghost,
                                                            true,
                                                            cx,
                                                            move |model, cx| {
                                                                if let Some(e) = model
                                                                    .pipelines_v4
                                                                    .instructions_editor
                                                                    .as_mut()
                                                                {
                                                                    e.confirm_delete_skill_id =
                                                                        Some(del_req_id.clone());
                                                                }
                                                                cx.notify();
                                                            },
                                                        )),
                                                ),
                                        )
                                        .when(is_confirming_del, |row| {
                                            row.child(
                                                div()
                                                    .pt_1()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .text_size(px(10.0))
                                                            .text_color(theme::danger())
                                                            .child("Delete from local chest?"),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .child(btn(
                                                                format!("skill-del-cancel:{}", skill.id),
                                                                "Keep",
                                                                ButtonVariant::Secondary,
                                                                true,
                                                                cx,
                                                                |model, cx| {
                                                                    if let Some(e) = model
                                                                        .pipelines_v4
                                                                        .instructions_editor
                                                                        .as_mut()
                                                                    {
                                                                        e.confirm_delete_skill_id = None;
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(btn(
                                                                format!("skill-del-confirm:{}", skill.id),
                                                                "Confirm delete",
                                                                ButtonVariant::Danger,
                                                                true,
                                                                cx,
                                                                move |model, cx| {
                                                                    let _ = model.delete_skill_v4(
                                                                        &del_confirm_id,
                                                                        cx,
                                                                    );
                                                                    if let Some(e) = model
                                                                        .pipelines_v4
                                                                        .instructions_editor
                                                                        .as_mut()
                                                                    {
                                                                        e.confirm_delete_skill_id = None;
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    ),
                                            )
                                        })
                                        .when(!is_editing, |row| {
                                            row.child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .children(preview_lines.into_iter().map(|line| {
                                                        div()
                                                            .text_size(px(10.0))
                                                            .text_color(theme::text_subtle())
                                                            .truncate()
                                                            .child(line)
                                                    })),
                                            )
                                        })
                                        .when(is_editing, |row| {
                                            row.child(ed.edit_skill_name_input.clone())
                                                .child(ed.editing_skill_body.clone())
                                        })
                                })),
                        )
                    }),
            );
        } else {
            let pid_edit = pid.clone();
            let aid_edit = aid.clone();
            panel = panel.child(btn(
                "work-agent-open-instructions",
                "Edit instructions",
                ButtonVariant::Secondary,
                true,
                cx,
                move |model, cx| {
                    model.open_v4_agent_inspector(pid_edit.clone(), aid_edit.clone(), None, cx);
                },
            ));
        }

        // Quick trigger for `F28-Q58` when inspecting Implementation's exhausted step.
        if pid == "implementation" && tile.urgency == crate::pipelines_v4::TileUrgency::NeedsYou {
            panel = panel.child(btn(
                "work-agent-q58-edit-approve",
                "Edit and approve staged files",
                ButtonVariant::Primary,
                true,
                cx,
                |model, cx| model.open_staged_edit_approve_v4(cx),
            ));
        }
    } else {
        panel = panel.child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(agent.summary),
        );
    }

    panel
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(btn(
                    "work-agent-go-pipelines",
                    "Go to Pipelines",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    |model, cx| {
                        model.dispatch_ui_command_no_window(
                            UiCommand::Navigate(AppView::Agents),
                            "work-panel-agent",
                            cx,
                        );
                    },
                ))
                .child(btn(
                    "work-agent-go-terminals",
                    "Terminals",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, cx| {
                        model
                            .select_pipelines_tab(crate::pipelines_v4::PipelinesTab::Terminals, cx);
                        model.dispatch_ui_command_no_window(
                            UiCommand::Navigate(AppView::Agents),
                            "work-panel-agent",
                            cx,
                        );
                    },
                ))
                .child(btn(
                    "work-agent-go-logs",
                    "Logs",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, cx| {
                        model.dispatch_ui_command_no_window(
                            UiCommand::Navigate(AppView::Logs),
                            "work-panel-agent",
                            cx,
                        );
                    },
                ))
                .child(btn(
                    "work-agent-close-tab",
                    "Close tab",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    move |model, cx| {
                        model.close_work_panel_agent_tab(&close_key, cx);
                    },
                )),
        )
        .into_any_element()
}

fn kv_line(k: &'static str, v: &str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_xs()
        .child(div().text_color(theme::text_subtle()).child(k))
        .child(
            div()
                .font_family(theme::FONT_MONO)
                .text_color(theme::text())
                .truncate()
                .child(v.to_string()),
        )
        .into_any_element()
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
        .flex()
        .items_center()
        .text_sm()
        .cursor_pointer()
        .when(is_active, |row| row.bg(theme::accent_soft()))
        .when(!is_active, |row| {
            row.hover(|style| style.bg(theme::hover_bg()))
        })
        .focus_visible(|style| style.bg(theme::accent_soft()))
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
        "{matches} result(s) in {scanned_files} file(s){}",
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
        .flex()
        .flex_col()
        .gap(px(2.0))
        .cursor_pointer()
        .hover(|style| style.bg(theme::hover_bg()))
        .focus_visible(|style| style.bg(theme::accent_soft()))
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
                .font_family(theme::FONT_MONO)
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
                let home = model.active_view() == AppView::Home;
                let (collapsed, _) = crate::context_rail::effective_collapsed(model, window, cx);
                let Some(focus) = model.work_panel.focus.as_mut() else {
                    return;
                };
                if std::mem::take(&mut focus.owned) && !home {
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
        let (_, forced) = crate::context_rail::effective_collapsed(self, window, cx);
        if !forced && self.context_rail_collapsed(cx) {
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

    /// Opens the panel on `tab`. Home has no panel, so the shortcut goes to Workspace first;
    /// a window too narrow for the panel says so instead.
    pub(crate) fn open_work_panel_tab(
        &mut self,
        tab: WorkPanelTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_view() == AppView::Home {
            self.select_view(AppView::Workspace, cx);
        }
        let (_, forced) = crate::context_rail::effective_collapsed(self, window, cx);
        if forced {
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
            "1 result(s) in 1 file(s) · partial results"
        );
        assert_eq!(
            search_summary(0, 0, true),
            "0 result(s) in 0 file(s) · partial results"
        );
        assert_eq!(
            search_summary(MAX_RESULTS, 7, true),
            "100 result(s) in 7 file(s) · partial results"
        );
        assert_eq!(search_summary(1, 1, false), "1 result(s) in 1 file(s)");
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
