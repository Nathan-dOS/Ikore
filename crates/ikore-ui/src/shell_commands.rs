//! Named command dispatch bus (`N157`), per-project remembered place (`UF8`), and
//! single-page shell transition choreography (`N200`, `N201`, `N238`).
//!
//! Every rail click, top-line control, `Ctrl+K` palette choice, `g`+letter navigation chord,
//! and keyboard shortcut dispatches through [`AppModel::dispatch_ui_command`] so action
//! execution stays auditable, uniform, and testable without coupling widgets directly.

use std::time::{Duration, Instant};

use gpui::{Context, Window};
use ikore_contracts::app_commands::AppCommandV1;

use crate::app_model::{AppModel, AppView};
use crate::appearance::service::{self, Refusal};
use crate::motion;
use crate::settings::SettingsPage;
use crate::theme::ThemeMode;
use crate::work_panel::WorkPanelTab;

const MAX_COMMAND_HISTORY: usize = 64;
pub(crate) const SAVE_FAILED: &str = "Couldn\u{2019}t save appearance. Try again.";

/// Named UI and domain commands dispatched by the shell, palette, and shortcuts (`N157`).
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UiCommand {
    Navigate(AppView),
    NavigateFromHome(AppView),
    BackToHome,
    OpenCommandPalette,
    CloseCommandPalette,
    ToggleTheme,
    SetTheme(ThemeMode),
    SetReducedMotion(bool),
    ToggleProjectsSidebar,
    ToggleWorkPanel,
    SelectWorkPanelTab(WorkPanelTab),
    OpenWorkPanelTab(WorkPanelTab),
    OpenAgentInspectorTab {
        key: String,
        label: String,
    },
    CloseAgentInspectorTab(String),
    ToggleAgentDock,
    NextNeedsYou,
    ToggleNeedsYou,
    OpenSettings(Option<SettingsPage>),
    ToggleSettings,
    ToggleBranchDropdown,
    ToggleNotifications,
    NewWork,
    InspectBranch(Option<String>),
    SelectProject {
        project_id: String,
        workspace_path: String,
    },
    SelectExecution {
        project_id: String,
        execution_id: String,
    },
    SelectPipeline(String),
    DispatchDomain(AppCommandV1),
}

impl UiCommand {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Navigate(_) => "shell.navigate",
            Self::NavigateFromHome(_) => "shell.navigate_from_home",
            Self::BackToHome => "shell.back_to_home",
            Self::OpenCommandPalette => "shell.palette.open",
            Self::CloseCommandPalette => "shell.palette.close",
            Self::ToggleTheme => "shell.theme.toggle",
            Self::SetTheme(_) => "shell.theme.set",
            Self::SetReducedMotion(_) => "shell.motion.set_reduced",
            Self::ToggleProjectsSidebar => "shell.sidebar.toggle",
            Self::ToggleWorkPanel => "shell.work_panel.toggle",
            Self::SelectWorkPanelTab(_) => "shell.work_panel.select_tab",
            Self::OpenWorkPanelTab(_) => "shell.work_panel.open_tab",
            Self::OpenAgentInspectorTab { .. } => "shell.work_panel.open_agent",
            Self::CloseAgentInspectorTab(_) => "shell.work_panel.close_agent",
            Self::ToggleAgentDock => "shell.agent_dock.toggle",
            Self::NextNeedsYou => "shell.next_needs_you",
            Self::ToggleNeedsYou => "shell.needs_you.toggle",
            Self::OpenSettings(_) => "shell.settings.open",
            Self::ToggleSettings => "shell.settings.toggle",
            Self::ToggleBranchDropdown => "shell.branch.toggle_dropdown",
            Self::ToggleNotifications => "shell.notifications.toggle",
            Self::NewWork => "shell.work.new",
            Self::InspectBranch(_) => "shell.branch.inspect",
            Self::SelectProject { .. } => "shell.project.select",
            Self::SelectExecution { .. } => "shell.execution.select",
            Self::SelectPipeline(_) => "shell.pipeline.select",
            Self::DispatchDomain(_) => "domain.app_command",
        }
    }
}

/// Recorded receipt for a dispatched [`UiCommand`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UiCommandReceipt {
    pub(crate) seq: u64,
    pub(crate) command_name: &'static str,
    pub(crate) source: &'static str,
    pub(crate) ok: bool,
    pub(crate) summary: String,
}

/// Per-project remembered place (`UF8`), persisted in `runtime_settings` under
/// `ui.project_place.<project_id>` (zero SQLite migration required).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ProjectPlaceState {
    pub(crate) active_view: String,
    pub(crate) inspected_branch: Option<String>,
    pub(crate) selected_execution_id: Option<String>,
    pub(crate) selected_pipeline_id: Option<String>,
    pub(crate) canvas_zoom: Option<f32>,
    pub(crate) canvas_pan: Option<[f32; 2]>,
    pub(crate) work_panel_tab: Option<String>,
    pub(crate) work_panel_collapsed: bool,
    pub(crate) terminal_scroll: Option<f32>,
}

impl ProjectPlaceState {
    pub(crate) fn preference_key(project_id: &str) -> String {
        format!("ui.project_place.{project_id}")
    }

    pub(crate) fn to_json_string(&self) -> String {
        serde_json::json!({
            "activeView": self.active_view,
            "inspectedBranch": self.inspected_branch,
            "selectedExecutionId": self.selected_execution_id,
            "selectedPipelineId": self.selected_pipeline_id,
            "canvasZoom": self.canvas_zoom,
            "canvasPan": self.canvas_pan,
            "workPanelTab": self.work_panel_tab,
            "workPanelCollapsed": self.work_panel_collapsed,
            "terminalScroll": self.terminal_scroll,
        })
        .to_string()
    }

    pub(crate) fn from_json_str(raw: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(raw).ok()?;
        let obj = value.as_object()?;
        let pan = obj
            .get("canvasPan")
            .and_then(|v| v.as_array())
            .and_then(|arr| {
                if arr.len() == 2 {
                    Some([arr[0].as_f64()? as f32, arr[1].as_f64()? as f32])
                } else {
                    None
                }
            });
        Some(Self {
            active_view: obj
                .get("activeView")
                .and_then(|v| v.as_str())
                .unwrap_or("home")
                .to_string(),
            inspected_branch: obj
                .get("inspectedBranch")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            selected_execution_id: obj
                .get("selectedExecutionId")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            selected_pipeline_id: obj
                .get("selectedPipelineId")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            canvas_zoom: obj
                .get("canvasZoom")
                .and_then(|v| v.as_f64())
                .map(|z| z as f32),
            canvas_pan: pan,
            work_panel_tab: obj
                .get("workPanelTab")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            work_panel_collapsed: obj
                .get("workPanelCollapsed")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            terminal_scroll: obj
                .get("terminalScroll")
                .and_then(|v| v.as_f64())
                .map(|s| s as f32),
        })
    }
}

/// Kind of single-page transition currently playing (`N200`, `N201`, `N238`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageTransitionKind {
    /// Rail elevator glide between two peer views (`680 ms`, `ease_page`).
    RailSlide { from_index: usize, to_index: usize },
    /// Container zoom from a Home card into a target view (`560 ms` + `240 ms`).
    HomeZoomIn,
    /// Reverse zoom back to Home (`480 ms`, `Esc` or "Back to Home").
    HomeZoomOut,
}

/// Live single-page shell transition & chord state.
#[derive(Debug, Default)]
pub(crate) struct ShellMotionState {
    pub(crate) active_transition: Option<(PageTransitionKind, Instant)>,
    /// True when the user arrived at the current view via a Home card zoom (`N238`).
    pub(crate) entered_from_home: bool,
    /// Pending `g` navigation chord (`g h`, `g f`, `g u`, ...), expiring after `900 ms`.
    pub(crate) pending_g_chord: Option<Instant>,
    /// Last time the right panel transitioned to collapsed, driving the `260 ms` reveal of
    /// the top-line "Show panel" button (`N211`).
    pub(crate) panel_collapsed_at: Option<Instant>,
    /// The last primary step by its key, until the key goes up: a key held down is one step.
    pub(crate) primary_down: Option<Instant>,
    /// Monotonic command sequence counter for [`UiCommandReceipt`].
    pub(crate) command_seq: u64,
}

impl ShellMotionState {
    pub(crate) const G_CHORD_TIMEOUT: Duration = Duration::from_millis(900);
    /// The longest a held key takes to repeat. Past it, the key went up in another window.
    const HELD: Duration = Duration::from_millis(1_200);

    /// The key of the primary step went down at `now`. False when it only repeats.
    pub(crate) fn presses_primary(&mut self, now: Instant) -> bool {
        let before = self.primary_down.replace(now);
        before.is_none_or(|before| now.saturating_duration_since(before) >= Self::HELD)
    }

    pub(crate) fn start_rail_slide(&mut self, from_index: usize, to_index: usize) {
        if from_index == to_index {
            return;
        }
        self.active_transition = Some((
            PageTransitionKind::RailSlide {
                from_index,
                to_index,
            },
            Instant::now(),
        ));
    }

    pub(crate) fn start_home_zoom_in(&mut self) {
        self.entered_from_home = true;
        self.active_transition = Some((PageTransitionKind::HomeZoomIn, Instant::now()));
    }

    pub(crate) fn start_home_zoom_out(&mut self) {
        self.entered_from_home = false;
        self.active_transition = Some((PageTransitionKind::HomeZoomOut, Instant::now()));
    }

    /// Evaluates the active page transition at `now`, returning `(kind, eased_progress)` while
    /// in flight and clearing it automatically once finished (or immediately in reduced motion
    /// after `REDUCED_FADE`).
    pub(crate) fn sample_transition(&mut self, now: Instant) -> Option<(PageTransitionKind, f32)> {
        let (kind, started) = self.active_transition?;
        let duration = if motion::reduced_motion() {
            motion::REDUCED_FADE
        } else {
            match kind {
                PageTransitionKind::RailSlide { .. } => motion::RAIL_TRANSITION,
                PageTransitionKind::HomeZoomIn => motion::HOME_ZOOM_IN + motion::HOME_ZOOM_REVEAL,
                PageTransitionKind::HomeZoomOut => motion::HOME_ZOOM_OUT,
            }
        };
        let elapsed = now.saturating_duration_since(started).as_secs_f32();
        let total = duration.as_secs_f32().max(0.01);
        if elapsed >= total {
            self.active_transition = None;
            return None;
        }
        let raw = (elapsed / total).clamp(0.0, 1.0);
        let eased = if motion::reduced_motion() {
            raw
        } else {
            motion::ease_page(raw)
        };
        Some((kind, eased))
    }

    /// Interpolates the rail active marker index during a `RailSlide` (`N201`), returning the
    /// exact continuous slot index so intermediate items light up briefly as the bar glides past.
    pub(crate) fn rail_marker_position(&self, current_index: usize, now: Instant) -> f32 {
        if motion::reduced_motion() {
            return current_index as f32;
        }
        let Some((
            PageTransitionKind::RailSlide {
                from_index,
                to_index,
            },
            started,
        )) = self.active_transition
        else {
            return current_index as f32;
        };
        let total = motion::RAIL_TRANSITION.as_secs_f32().max(0.01);
        let elapsed = now.saturating_duration_since(started).as_secs_f32();
        if elapsed >= total {
            return to_index as f32;
        }
        let eased = motion::ease_page((elapsed / total).clamp(0.0, 1.0));
        from_index as f32 + (to_index as f32 - from_index as f32) * eased
    }

    pub(crate) fn arm_g_chord(&mut self) {
        self.pending_g_chord = Some(Instant::now());
    }

    pub(crate) fn consume_g_chord(&mut self, key: &str, now: Instant) -> Option<AppView> {
        let armed_at = self.pending_g_chord?;
        self.pending_g_chord = None;
        if now.saturating_duration_since(armed_at) > Self::G_CHORD_TIMEOUT {
            return None;
        }
        g_chord_target(key)
    }

    pub(crate) fn is_g_chord_active(&self, now: Instant) -> bool {
        self.pending_g_chord
            .is_some_and(|at| now.saturating_duration_since(at) <= Self::G_CHORD_TIMEOUT)
    }

    pub(crate) fn clear_g_chord(&mut self) {
        self.pending_g_chord = None;
    }
}

/// Maps the second key of a `g <key>` navigation chord to its v4 screen.
pub(crate) fn g_chord_target(key: &str) -> Option<AppView> {
    match key.to_ascii_lowercase().as_str() {
        "h" => Some(AppView::Home),
        "f" => Some(AppView::Forge),
        "u" => Some(AppView::Pulsations),
        "o" => Some(AppView::Vault),
        "p" => Some(AppView::Agents),
        "l" => Some(AppView::Logs),
        "e" => Some(AppView::Learning),
        "c" => Some(AppView::Chat),
        "n" => Some(AppView::Notes),
        "w" => Some(AppView::Workspace),
        _ => None,
    }
}

impl AppModel {
    /// Dispatches a named [`UiCommand`] with window access (preferred path for interactive UI).
    pub(crate) fn dispatch_ui_command(
        &mut self,
        command: UiCommand,
        source: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> UiCommandReceipt {
        let command_name = command.name();
        self.left_by_hand(&command, cx);
        let (ok, summary) = match command {
            UiCommand::Navigate(view) => {
                self.navigate_with_transition(view, false, cx);
                (true, format!("Navigated to {}", view.short_label()))
            }
            UiCommand::NavigateFromHome(view) => {
                self.navigate_with_transition(view, true, cx);
                (true, format!("Zoomed from Home to {}", view.short_label()))
            }
            UiCommand::BackToHome => {
                self.back_to_home(cx);
                (true, "Returned to Home".into())
            }
            UiCommand::OpenCommandPalette => {
                self.open_command_palette(window, cx);
                (true, "Opened command palette".into())
            }
            UiCommand::CloseCommandPalette => {
                self.close_command_palette(true, window, cx);
                (true, "Closed command palette".into())
            }
            UiCommand::ToggleTheme => self.choose_theme_mode(crate::theme::mode().toggle(), cx),
            UiCommand::SetTheme(mode) => self.choose_theme_mode(mode, cx),
            UiCommand::SetReducedMotion(enabled) => {
                self.set_app_reduced_motion(enabled, cx);
                (
                    true,
                    if enabled {
                        "Reduced motion enabled".into()
                    } else {
                        "Reduced motion following OS".into()
                    },
                )
            }
            UiCommand::ToggleProjectsSidebar => {
                self.toggle_projects_sidebar(cx);
                (true, "Toggled projects sidebar".into())
            }
            UiCommand::ToggleWorkPanel => {
                self.toggle_work_panel(window, cx);
                (true, "Toggled work panel".into())
            }
            UiCommand::SelectWorkPanelTab(tab) => {
                self.select_work_panel_tab(tab, window, cx);
                (true, format!("Selected work panel tab {}", tab.label()))
            }
            UiCommand::OpenWorkPanelTab(tab) => {
                self.open_work_panel_tab(tab, window, cx);
                (true, format!("Opened work panel tab {}", tab.label()))
            }
            UiCommand::OpenAgentInspectorTab { key, label } => {
                self.open_work_panel_agent_tab(key, label.clone(), window, cx);
                (true, format!("Opened agent tab {label}"))
            }
            UiCommand::CloseAgentInspectorTab(key) => {
                self.close_work_panel_agent_tab(&key, cx);
                (true, format!("Closed agent tab {key}"))
            }
            UiCommand::ToggleAgentDock => {
                self.toggle_agent_dock(AppModel::shell_body_height(window), cx);
                (true, "Toggled agent terminal dock".into())
            }
            UiCommand::NextNeedsYou if self.home_has_the_queue() => {
                self.show_home_queue(true, cx);
                (true, "Opened the next of the queue".into())
            }
            UiCommand::ToggleNeedsYou if self.home_has_the_queue() => {
                self.show_home_queue(false, cx);
                (true, "Went to what needs you".into())
            }
            UiCommand::NextNeedsYou => {
                let jumped = self.jump_to_next_needs_you(window, cx);
                (
                    true,
                    if jumped {
                        "Jumped to next item needing attention".into()
                    } else {
                        "Nothing currently needs your attention".into()
                    },
                )
            }
            UiCommand::ToggleNeedsYou => {
                // Before the first reading of the core, the counter goes to what it counted.
                if self.needs_you.loaded || self.needs_you.open {
                    self.toggle_needs_you(cx);
                } else {
                    self.jump_to_next_needs_you(window, cx);
                }
                (true, "Toggled what needs you".into())
            }
            UiCommand::OpenSettings(page) => {
                self.open_settings(page, cx);
                (true, "Opened Settings".into())
            }
            UiCommand::ToggleSettings => {
                self.toggle_settings(cx);
                (true, "Toggled Settings".into())
            }
            UiCommand::ToggleBranchDropdown => {
                self.toggle_sky_branch_dropdown(cx);
                (true, "Toggled branch menu".into())
            }
            UiCommand::ToggleNotifications => {
                self.toggle_notification_history(window, cx);
                (true, "Toggled notifications".into())
            }
            UiCommand::NewWork => {
                self.forge_action(crate::forge::ForgeAction::New(false), cx);
                self.write_last_draft(window, cx);
                (true, "Opened new work composer".into())
            }
            UiCommand::InspectBranch(branch) => {
                let label = branch.clone().unwrap_or_else(|| "active branch".into());
                self.set_inspected_branch(branch, cx);
                (true, format!("Inspecting {label}"))
            }
            UiCommand::SelectProject {
                project_id,
                workspace_path,
            } => {
                self.switch_project_preserving_place(&project_id, workspace_path, cx);
                (true, format!("Switched to project {project_id}"))
            }
            UiCommand::SelectExecution {
                project_id,
                execution_id,
            } => {
                self.sync_select_execution(&project_id, execution_id.clone(), cx);
                (true, format!("Selected execution {execution_id}"))
            }
            UiCommand::SelectPipeline(pipeline_id) => {
                self.sync_select_pipeline(pipeline_id.clone(), cx);
                (true, format!("Selected pipeline {pipeline_id}"))
            }
            UiCommand::DispatchDomain(domain_cmd) => self.handle_domain_command(domain_cmd, cx),
        };

        self.record_command_receipt(command_name, source, ok, summary)
    }

    /// Dispatches a [`UiCommand`] when no `&mut Window` is available (e.g., button callbacks
    /// that only receive `&mut Context<AppModel>`).
    pub(crate) fn dispatch_ui_command_no_window(
        &mut self,
        command: UiCommand,
        source: &'static str,
        cx: &mut Context<Self>,
    ) -> UiCommandReceipt {
        let command_name = command.name();
        self.left_by_hand(&command, cx);
        let (ok, summary) = match command {
            UiCommand::Navigate(view) => {
                self.navigate_with_transition(view, false, cx);
                (true, format!("Navigated to {}", view.short_label()))
            }
            UiCommand::NavigateFromHome(view) => {
                self.navigate_with_transition(view, true, cx);
                (true, format!("Zoomed from Home to {}", view.short_label()))
            }
            UiCommand::BackToHome => {
                self.back_to_home(cx);
                (true, "Returned to Home".into())
            }
            UiCommand::ToggleTheme => self.choose_theme_mode(crate::theme::mode().toggle(), cx),
            UiCommand::SetTheme(mode) => self.choose_theme_mode(mode, cx),
            UiCommand::SetReducedMotion(enabled) => {
                self.set_app_reduced_motion(enabled, cx);
                (
                    true,
                    if enabled {
                        "Reduced motion enabled".into()
                    } else {
                        "Reduced motion following OS".into()
                    },
                )
            }
            UiCommand::ToggleProjectsSidebar => {
                self.toggle_projects_sidebar(cx);
                (true, "Toggled projects sidebar".into())
            }
            UiCommand::ToggleWorkPanel => {
                self.toggle_context_rail(cx);
                (true, "Toggled work panel".into())
            }
            UiCommand::OpenSettings(page) => {
                self.open_settings(page, cx);
                (true, "Opened Settings".into())
            }
            UiCommand::ToggleSettings => {
                self.toggle_settings(cx);
                (true, "Toggled Settings".into())
            }
            UiCommand::ToggleBranchDropdown => {
                self.toggle_sky_branch_dropdown(cx);
                (true, "Toggled branch menu".into())
            }
            UiCommand::NewWork => {
                self.forge_action(crate::forge::ForgeAction::New(false), cx);
                (true, "Opened new work composer".into())
            }
            UiCommand::InspectBranch(branch) => {
                let label = branch.clone().unwrap_or_else(|| "active branch".into());
                self.set_inspected_branch(branch, cx);
                (true, format!("Inspecting {label}"))
            }
            UiCommand::SelectProject {
                project_id,
                workspace_path,
            } => {
                self.switch_project_preserving_place(&project_id, workspace_path, cx);
                (true, format!("Switched to project {project_id}"))
            }
            UiCommand::SelectExecution {
                project_id,
                execution_id,
            } => {
                self.sync_select_execution(&project_id, execution_id.clone(), cx);
                (true, format!("Selected execution {execution_id}"))
            }
            UiCommand::SelectPipeline(pipeline_id) => {
                self.sync_select_pipeline(pipeline_id.clone(), cx);
                (true, format!("Selected pipeline {pipeline_id}"))
            }
            UiCommand::DispatchDomain(domain_cmd) => self.handle_domain_command(domain_cmd, cx),
            other => (
                false,
                format!("Command {} requires an active window", other.name()),
            ),
        };
        self.record_command_receipt(command_name, source, ok, summary)
    }

    fn record_command_receipt(
        &mut self,
        command_name: &'static str,
        source: &'static str,
        ok: bool,
        summary: String,
    ) -> UiCommandReceipt {
        self.shell_motion.command_seq = self.shell_motion.command_seq.saturating_add(1);
        let receipt = UiCommandReceipt {
            seq: self.shell_motion.command_seq,
            command_name,
            source,
            ok,
            summary,
        };
        if self.command_history.len() >= MAX_COMMAND_HISTORY {
            self.command_history.remove(0);
        }
        self.command_history.push(receipt.clone());
        receipt
    }

    fn handle_domain_command(
        &mut self,
        command: AppCommandV1,
        _cx: &mut Context<Self>,
    ) -> (bool, String) {
        let violations = command.validate();
        if !violations.is_empty() {
            return (
                false,
                format!(
                    "Domain command rejected ({} violation(s))",
                    violations.len()
                ),
            );
        }
        (
            true,
            format!("Accepted domain command {}", command.command_id.as_str()),
        )
    }

    /// A command that goes to another place ends the visit and takes the review away, unless it
    /// is the visit itself on its way.
    fn left_by_hand(&mut self, command: &UiCommand, cx: &mut Context<Self>) {
        let leaves = matches!(
            command,
            UiCommand::Navigate(_)
                | UiCommand::NavigateFromHome(_)
                | UiCommand::BackToHome
                | UiCommand::SelectProject { .. }
        );
        if leaves && !self.is_opening_visit() {
            self.forget_visit();
            self.leave_checkpoint_review(cx);
        }
    }

    pub(crate) fn navigate_with_transition(
        &mut self,
        target: AppView,
        from_home_card: bool,
        cx: &mut Context<Self>,
    ) {
        let current = self.active_view();
        if current == target {
            if from_home_card {
                self.shell_motion.entered_from_home = false;
            }
            return;
        }
        if from_home_card && current == AppView::Home && target != AppView::Home {
            self.shell_motion.start_home_zoom_in();
        } else {
            // Clicking `Home` in the rail uses the 680 ms vertical rail elevator (`N238`);
            // reverse zoom is reserved for `Esc` and the "Back to Home" pill (`UiCommand::BackToHome`).
            self.shell_motion.entered_from_home = false;
            if let (Some(from_idx), Some(to_idx)) = (
                crate::shell::rail_view_index(current),
                crate::shell::rail_view_index(target),
            ) {
                self.shell_motion.start_rail_slide(from_idx, to_idx);
            }
        }
        self.select_view(target, cx);
    }

    /// The theme commands: the mode of the look in use changes as soon as it is saved.
    fn choose_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) -> (bool, String) {
        match service::choose_mode(mode, cx) {
            Ok(()) | Err(Refusal::Same) => (true, format!("Theme set to {}", mode.label())),
            Err(refusal) => {
                let why = match refusal {
                    Refusal::Saving => "The appearance is still being saved.",
                    Refusal::Unread | Refusal::Replaces => "Your saved appearance is unavailable.",
                    _ => SAVE_FAILED,
                };
                self.set_status_message(why);
                cx.notify();
                (false, why.into())
            }
        }
    }

    /// The look in use, or what is known of the saved one, changed.
    pub(crate) fn appearance_changed(&mut self, cx: &mut Context<Self>) {
        let ended = cx.global::<service::Service>().outcome();
        if ended != self.appearance_seen {
            self.appearance_seen = ended;
            if matches!(ended, Some((_, false))) {
                self.set_status_message(SAVE_FAILED);
            }
        }
        cx.notify();
    }

    /// Updates app-level reduced motion preference and persists `ui.reduced_motion`.
    pub(crate) fn set_app_reduced_motion(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.app_reduced_motion = enabled;
        crate::motion::set_app_reduced_motion(enabled);
        self.persist_ui_preference("ui.reduced_motion", if enabled { "true" } else { "false" });
        cx.notify();
    }

    pub(crate) fn persist_ui_preference(&self, key: &str, value: &str) {
        if let Some(core) = self.core.as_ref() {
            let _ = core.persistence().set_ui_preference(key, value);
        }
    }

    pub(crate) fn read_ui_preference(&self, key: &str) -> Option<String> {
        self.core
            .as_ref()
            .and_then(|core| core.persistence().get_ui_preference(key).ok().flatten())
    }

    /// Loads the saved appearance and reduced-motion preference once on startup (unless
    /// overridden by QA env flags).
    pub(crate) fn hydrate_ui_preferences(&mut self, cx: &mut Context<Self>) {
        crate::visual_qa::start_appearance(self.core.clone(), cx);
        if let Some(raw_rm) = self.read_ui_preference("ui.reduced_motion") {
            let enabled = matches!(raw_rm.as_str(), "1" | "true" | "on");
            self.app_reduced_motion = enabled;
            crate::motion::set_app_reduced_motion(enabled);
        }
    }

    /// Captures the current project's place (`UF8`) into memory and `runtime_settings`.
    pub(crate) fn capture_current_project_place(&mut self, cx: &gpui::App) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let (zoom, pan) = self.agents_canvas.viewport();
        let state = ProjectPlaceState {
            active_view: self.active_view().id().to_string(),
            inspected_branch: self.inspected_branch.clone(),
            selected_execution_id: self
                .pulsations
                .read(cx)
                .active_pulsation_id
                .as_ref()
                .map(ToString::to_string),
            selected_pipeline_id: self.agents.read(cx).selected_pipeline.clone(),
            canvas_zoom: Some(zoom),
            canvas_pan: Some(pan),
            work_panel_tab: self.work_panel.tab.saved_id().map(str::to_owned),
            work_panel_collapsed: self.context_rail_collapsed(cx),
            terminal_scroll: None,
        };
        let json = state.to_json_string();
        self.persist_ui_preference(&ProjectPlaceState::preference_key(&project_id), &json);
        self.project_places.insert(project_id, state);
    }

    /// Restores the remembered place (`UF8`) for `project_id` if one was saved earlier.
    pub(crate) fn restore_project_place(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.restore_project_place_for_session(project_id, true, cx)
    }

    /// Restores per-project remembered place (`UF8`) during session hydration without clobbering
    /// freshly restored workspace tabs or an explicit session view when `restore_view` is false.
    pub(crate) fn restore_project_place_for_session(
        &mut self,
        project_id: &str,
        restore_view: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let place = self.project_places.get(project_id).cloned().or_else(|| {
            let raw = self.read_ui_preference(&ProjectPlaceState::preference_key(project_id))?;
            ProjectPlaceState::from_json_str(&raw)
        });
        let Some(place) = place else {
            return false;
        };
        self.project_places
            .insert(project_id.to_string(), place.clone());
        let view = AppView::from_id(&place.active_view);
        self.inspected_branch = place.inspected_branch;
        if let Some(exec_id) = place.selected_execution_id {
            self.pulsations.update(cx, |p, _| {
                p.active_pulsation_id = Some(exec_id.into());
            });
        }
        if let Some(pipeline_id) = place.selected_pipeline_id {
            self.agents.update(cx, |a, _| {
                a.selected_pipeline = Some(pipeline_id);
            });
        }
        if let (Some(zoom), Some(pan)) = (place.canvas_zoom, place.canvas_pan)
            && zoom.is_finite()
            && zoom > 0.1
            && pan[0].is_finite()
            && pan[1].is_finite()
        {
            self.agents_canvas.set_viewport(zoom, pan);
        }
        if let Some(tab_id) = place.work_panel_tab.as_deref()
            && let Some(tab) = WorkPanelTab::from_id(tab_id)
        {
            self.work_panel.tab = tab;
        }
        self.navigation.update(cx, |nav, _| {
            nav.context_rail_collapsed = place.work_panel_collapsed;
        });
        if restore_view {
            self.select_view(view, cx);
        }
        true
    }

    /// Switches project while capturing the outgoing project's place and restoring the target's (`UF8`).
    pub(crate) fn switch_project_preserving_place(
        &mut self,
        project_id: &str,
        workspace_path: String,
        cx: &mut Context<Self>,
    ) {
        self.capture_current_project_place(cx);
        let current_project_id = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string);
        if current_project_id.as_deref() == Some(project_id) {
            self.restore_project_place(project_id, cx);
            return;
        }
        if self.workspace_backend.is_some() {
            self.open_selected_workspace(workspace_path, cx);
        } else {
            self.workspace.update(cx, |ws, _| {
                ws.project_id = Some(project_id.to_string().into());
                ws.root_path = Some(workspace_path.into());
            });
            self.restore_project_place(project_id, cx);
        }
    }

    /// Sets the inspected branch (read-only view when different from the active checkout branch).
    pub(crate) fn set_inspected_branch(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        let active = self.active_branch_name(cx);
        self.inspected_branch = branch.filter(|b| active.as_deref() != Some(b.as_str()));
        self.capture_current_project_place(cx);
        self.refresh_pipelines_v4(cx);
        self.recompute_v4_preflight(cx);
        cx.notify();
    }

    /// Active checked-out branch name (from Sky overview/notices, sidebar active branch, or `main`).
    pub(crate) fn active_branch_name(&self, cx: &gpui::App) -> Option<String> {
        if let Some(branch) = self.sky.current_branch()
            && !branch.trim().is_empty()
        {
            return Some(branch.to_string());
        }
        let ws = self.workspace.read(cx);
        if let Some(project_id) = ws.project_id.as_ref().map(AsRef::as_ref)
            && let Some(branches) = self.projects_sidebar.branches_by_project.get(project_id)
            && let Some(active) = branches.iter().find(|b| b.active)
            && !active.name.trim().is_empty()
        {
            return Some(active.name.clone());
        }
        ws.root_path.as_ref().map(|_| "main".to_string())
    }

    /// Effective branch currently displayed (either the inspected read-only branch or active branch).
    pub(crate) fn displayed_branch(&self, cx: &gpui::App) -> Option<(String, bool)> {
        let active = self.active_branch_name(cx);
        match (&self.inspected_branch, active) {
            (Some(inspected), Some(active)) if inspected != &active => {
                Some((inspected.clone(), true))
            }
            (Some(inspected), None) => Some((inspected.clone(), true)),
            (_, Some(active)) => Some((active, false)),
            _ => None,
        }
    }

    /// Synchronized selection across sidebar, canvas, right panel, and bottom dock (`UF5`).
    pub(crate) fn sync_select_execution(
        &mut self,
        project_id: &str,
        execution_id: String,
        cx: &mut Context<Self>,
    ) {
        let open_project = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string);
        if open_project.as_deref() != Some(project_id)
            && let Some(path) = self
                .projects_sidebar
                .projects
                .iter()
                .find(|p| p.project.id == project_id)
                .map(|p| p.project.workspace_path.clone())
        {
            self.switch_project_preserving_place(project_id, path, cx);
        }
        self.select_pulsation(execution_id.clone(), cx);
        self.agents.update(cx, |agents, _| {
            agents.selected_pipeline_run = Some(execution_id);
        });
        self.capture_current_project_place(cx);
        cx.notify();
    }

    /// Synchronized pipeline selection across Pipelines view, right panel, and dock (`UF5`).
    pub(crate) fn sync_select_pipeline(&mut self, pipeline_id: String, cx: &mut Context<Self>) {
        self.agents.update(cx, |agents, _| {
            agents.selected_pipeline = Some(pipeline_id);
        });
        self.sync_viewing_execution(cx);
        self.capture_current_project_place(cx);
        cx.notify();
    }

    /// Jumps to the highest-priority item currently waiting for human action (`Ctrl+J`, `N180`).
    pub(crate) fn jump_to_next_needs_you(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // The card answers it over the screen, from any project (`N163`). Once the list was read,
        // it is also what says that nothing waits: the key never starts something else.
        if self.needs_you.open || self.needs_you.loaded || self.needs_you.count() > 0 {
            self.open_needs_you(None, cx);
            return self.needs_you.count() > 0;
        }
        let (hitl_id, failure_id) = {
            let pulsations = self.pulsations.read(cx);
            let hitl = pulsations
                .hitl_checkpoints
                .first()
                .map(|c| c.pulsation_id.clone());
            let failure = pulsations
                .failure_checkpoints
                .first()
                .map(|c| c.pulsation_id.clone())
                .or_else(|| {
                    pulsations
                        .verification_error_checkpoints
                        .first()
                        .map(|c| c.pulsation_id.clone())
                });
            (hitl, failure)
        };
        if let Some(pulsation_id) = hitl_id {
            self.select_pulsation(pulsation_id.clone(), cx);
            self.pulsations.update(cx, |p, _| {
                p.detail_section = crate::pulsations::PulsationDetailSection::Review;
            });
            self.navigate_with_transition(AppView::Pulsations, false, cx);
            return true;
        }
        if let Some(pulsation_id) = failure_id {
            self.select_pulsation(pulsation_id, cx);
            self.navigate_with_transition(AppView::Pulsations, false, cx);
            return true;
        }
        if let Some(chip_id) = self.resolution.read(cx).chips.first().map(|c| c.id.clone()) {
            self.toggle_resolution_chip(chip_id, cx);
            return true;
        }
        if !self.agents.read(cx).fallbacks.is_empty() {
            self.navigate_with_transition(AppView::Agents, false, cx);
            return true;
        }
        if let Some((project, kind, id)) = self.waiting_runs(cx).into_iter().next() {
            self.open_sidebar_session(&project, kind, id, Some(window), cx);
            return true;
        }
        let steps = crate::flow::next_steps(self, cx);
        if let Some(first) = steps.into_iter().next() {
            self.run_next_step(first.target, window, cx);
            return true;
        }
        self.push_header_notice(
            crate::session::HeaderNoticeKind::Notice,
            "Nothing waits for you.",
            cx,
        );
        false
    }

    /// Everything that waits for the developer: the decisions of the open project and the runs
    /// of every project.
    pub(crate) fn total_needs_you_count(&self, cx: &gpui::App) -> usize {
        let badges = self.sidebar_badges(cx);
        if self.needs_you.loaded {
            // The list has the clarifications too.
            return self.needs_you.count();
        }
        badges.engine_pending_decisions
            + badges.agent_fallbacks
            + badges.clarifications
            + self.waiting_runs(cx).len()
    }

    /// Runs that wait for the developer and that the decisions of the open project do not count
    /// yet: its pipeline runs, and any run of another project.
    pub(crate) fn waiting_runs(
        &self,
        cx: &gpui::App,
    ) -> Vec<(String, ikore_core::persistence_service::SessionKind, String)> {
        use ikore_core::persistence_service::{SessionKind, SessionStatus};
        let open = self.open_project_id(cx);
        self.projects_sidebar
            .projects
            .iter()
            .flat_map(|entry| {
                let is_open = Some(&entry.project.id) == open.as_ref();
                entry
                    .sessions
                    .iter()
                    .filter(move |session| {
                        session.status == SessionStatus::NeedsYou
                            && match session.kind {
                                SessionKind::Pipeline => true,
                                SessionKind::Pulsation => !is_open,
                                SessionKind::Feature | SessionKind::Conversation => false,
                            }
                    })
                    .map(|session| (entry.project.id.clone(), session.kind, session.id.clone()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    #[test]
    fn g_chord_maps_every_v4_screen_and_expires_after_timeout() {
        let mut motion = ShellMotionState::default();
        let start = Instant::now();
        motion.pending_g_chord = Some(start);
        assert_eq!(
            motion.consume_g_chord("p", start + Duration::from_millis(200)),
            Some(AppView::Agents)
        );
        // Consumed chord cannot fire twice.
        assert_eq!(
            motion.consume_g_chord("h", start + Duration::from_millis(250)),
            None
        );

        motion.pending_g_chord = Some(start);
        assert_eq!(
            motion.consume_g_chord("h", start + Duration::from_millis(1200)),
            None
        );

        assert_eq!(g_chord_target("h"), Some(AppView::Home));
        assert_eq!(g_chord_target("f"), Some(AppView::Forge));
        assert_eq!(g_chord_target("u"), Some(AppView::Pulsations));
        assert_eq!(g_chord_target("o"), Some(AppView::Vault));
        assert_eq!(g_chord_target("p"), Some(AppView::Agents));
        assert_eq!(g_chord_target("l"), Some(AppView::Logs));
        assert_eq!(g_chord_target("e"), Some(AppView::Learning));
        assert_eq!(g_chord_target("c"), Some(AppView::Chat));
        assert_eq!(g_chord_target("n"), Some(AppView::Notes));
        assert_eq!(g_chord_target("w"), Some(AppView::Workspace));
        assert_eq!(g_chord_target("z"), None);
    }

    #[test]
    fn rail_marker_interpolates_smoothly_and_snaps_in_reduced_motion() {
        let _guard = crate::motion::MotionTestGuard::new();
        crate::motion::set_qa_motion_override(Some(false));
        let mut state = ShellMotionState::default();
        let start = Instant::now();
        state.active_transition = Some((
            PageTransitionKind::RailSlide {
                from_index: 0,
                to_index: 4,
            },
            start,
        ));
        let mid = state.rail_marker_position(4, start + Duration::from_millis(340));
        assert!(mid > 0.5 && mid < 4.0, "mid={mid}");
        let end = state.rail_marker_position(4, start + Duration::from_millis(750));
        assert!((end - 4.0).abs() < 1e-4, "end={end}");

        crate::motion::set_qa_motion_override(Some(true));
        let snapped = state.rail_marker_position(4, start + Duration::from_millis(100));
        assert!((snapped - 4.0).abs() < 1e-4, "snapped={snapped}");
    }

    #[gpui::test]
    fn switching_projects_preserves_and_restores_each_project_place_uf8(
        cx: &mut gpui::TestAppContext,
    ) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            model.workspace.update(cx, |ws, _| {
                ws.project_id = Some("proj-alpha".into());
                ws.root_path = Some("C:/work/alpha".into());
            });
            model.select_view(AppView::Agents, cx);
            model.set_inspected_branch(Some("feat/auth".into()), cx);
            model.agents_canvas.set_viewport(1.45, [120.0, -40.0]);
            model.set_context_rail_collapsed(true, cx);

            // Switch to project beta -> starts clean, set different view and state.
            model.switch_project_preserving_place("proj-beta", "C:/work/beta".into(), cx);
            model.select_view(AppView::Logs, cx);
            model.set_inspected_branch(None, cx);
            model.set_context_rail_collapsed(false, cx);

            // Switch back to project alpha -> restores exact place!
            model.switch_project_preserving_place("proj-alpha", "C:/work/alpha".into(), cx);
            assert_eq!(model.active_view(), AppView::Agents);
            assert_eq!(model.inspected_branch.as_deref(), Some("feat/auth"));
            let (zoom, pan) = model.agents_canvas.viewport();
            assert!((zoom - 1.45).abs() < 1e-4);
            assert_eq!(pan, [120.0, -40.0]);
            assert!(model.context_rail_collapsed(cx));

            // Switch back to project beta -> restores Logs & uncollapsed panel!
            model.switch_project_preserving_place("proj-beta", "C:/work/beta".into(), cx);
            assert_eq!(model.active_view(), AppView::Logs);
            assert!(!model.context_rail_collapsed(cx));
        });
    }
}
