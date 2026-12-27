//! Moving around the `Pipelines` screen and out of it: opening, leaving and arranging tiles,
//! loading what they show, the links between them and the jumps to the other screens (`N186`).

use ikore_core::companion_reach::{Attachment, AttachmentKind};
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Window};
use ikore_contracts::pipeline_file::{PipelineInputPort, PortTrigger};
use ikore_core::AppCore;
use ikore_core::persistence_service::{
    EditableCandidate, ResolveStageFailureRequest, StageFailureDecision,
};

use super::load::{self, LoadRequest};
use super::world::CameraFlight;
use super::{
    GridTileKind, IMPLEMENTATION, LinkMode, PipelinesTab, PipelinesZoom, ResourceActionConfirm,
    ResourceConfirmKind, TileUrgency,
};
use crate::agent_dock::DockMode;
use crate::agents::AgentIdentifier;
use crate::app_model::{AppModel, AppView};
use crate::shell_commands::UiCommand;

/// Tabs of open pipelines the toolbar keeps.
const OPEN_TABS: usize = 5;
/// How old what the screen shows may get before it is read again: a file may change outside.
const STALE_AFTER: Duration = Duration::from_secs(15);
/// How often the `Resources` tab measures while it is open (`I39`).
const RESOURCE_TICK: Duration = Duration::from_secs(2);

impl AppModel {
    /// The core the screen reads and writes; the demonstration has none, whatever the app opened.
    pub(crate) fn pipelines_core(&self) -> Option<Arc<AppCore>> {
        self.core.clone().filter(|_| !self.pipelines_v4.demo)
    }

    pub(crate) fn open_project_id(&self, cx: &gpui::App) -> Option<String> {
        self.workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
    }

    pub(crate) fn open_project_name(&self, cx: &gpui::App) -> Option<String> {
        let id = self.open_project_id(cx)?;
        self.projects_sidebar
            .projects
            .iter()
            .find(|entry| entry.project.id == id)
            .map(|entry| entry.project.name.clone())
            .or_else(|| {
                let root = self.workspace.read(cx).root_path.clone()?;
                std::path::Path::new(root.as_ref())
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
    }

    // -------------------------------------------------------------- loading

    /// Reads the pipelines, runs and drawings again, off the interface thread. A refresh asked
    /// for while one runs is done once, after it.
    pub(crate) fn refresh_pipelines_v4(&mut self, cx: &mut Context<Self>) {
        self.hydrate_pipelines_v4_local_state(cx);
        #[cfg(any(test, feature = "visual-qa"))]
        if self.pipelines_v4.demo {
            self.show_demo_branch();
            return;
        }
        let (Some(core), Some(project_id)) = (self.pipelines_core(), self.open_project_id(cx))
        else {
            return;
        };
        if self.pipelines_v4.load_task.is_some() {
            self.pipelines_v4.load_again = true;
            return;
        }
        let stage_models = self
            .agents
            .read(cx)
            .snapshot
            .iter()
            .flat_map(|snapshot| &snapshot.agents)
            .filter_map(|agent| {
                let (_, stage, _) = ikore_core::orchestration::catalog::STAGES
                    .iter()
                    .find(|(_, _, role)| *role == agent.config.agent_role)?;
                let cli = agent.config.execution_mode
                    == ikore_core::terminals::AgentExecutionMode::CliProcess;
                Some((
                    *stage,
                    (
                        cli.then(|| agent.config.backend.as_str().to_owned()),
                        agent.config.model.clone().filter(|_| cli),
                    ),
                ))
            })
            .collect();
        let request = LoadRequest {
            project_id: project_id.clone(),
            branch: self.inspected_branch.clone(),
            shown_runs: self.pipelines_v4.shown_runs.clone(),
            stage_models,
        };
        let runtime = core.runtime_handle().clone();
        self.pipelines_v4.load_task = Some(cx.spawn(async move |this, cx| {
            let loaded = runtime
                .spawn_blocking(move || load::load(&core, &request))
                .await;
            this.update(cx, |model, cx| {
                model.pipelines_v4.load_task = None;
                model.pipelines_v4.loaded_at = Some(std::time::Instant::now());
                if let Ok(loaded) = loaded
                    && model.open_project_id(cx).as_deref() == Some(&project_id)
                {
                    model.apply_pipelines_load(loaded, cx);
                }
                if std::mem::take(&mut model.pipelines_v4.load_again) {
                    model.refresh_pipelines_v4(cx);
                }
            })
            .ok();
        }));
    }

    /// Reads the pipelines again when a run of the open project moved, or when what is on screen
    /// got old. Called on every poll of the app.
    pub(crate) fn follow_pipelines_v4(&mut self, runs_moved: bool, cx: &mut Context<Self>) {
        let state = &self.pipelines_v4;
        let on_screen = self.active_view() == AppView::Agents;
        if state.demo || (!on_screen && state.tiles.is_empty()) {
            return;
        }
        let old = state
            .loaded_at
            .is_none_or(|loaded| loaded.elapsed() >= STALE_AFTER);
        // Nothing moves under the pointer.
        if (runs_moved || (on_screen && old)) && state.stage.drag.is_none() {
            self.refresh_pipelines_v4(cx);
        }
    }

    fn apply_pipelines_load(&mut self, loaded: load::PipelinesLoad, cx: &mut Context<Self>) {
        let state = &mut self.pipelines_v4;
        state.tiles = loaded.tiles;
        for tile in &mut state.tiles {
            if let Some(unsaved) = state.unsaved_files.get_mut(&tile.id) {
                if let Some(current) = &tile.file
                    && unsaved.base_sha256 != tile.content_sha256
                {
                    unsaved.rebase(current, &tile.content_sha256);
                }
                tile.file = Some(unsaved.file.clone());
            }
        }
        state.inter_arrows = loaded.arrows;
        state.generic_agents = loaded.generic_agents;
        state.editable_candidates = loaded.editable_candidates;
        state.allowed_models = loaded.allowed_models;
        let known = |id: &String| state.tiles.iter().any(|tile| &tile.id == id);
        state.open_pipeline_tabs.retain(known);
        let gone = match &state.zoom {
            PipelinesZoom::Overview => false,
            PipelinesZoom::InsidePipeline { pipeline_id, .. } => !known(pipeline_id),
            PipelinesZoom::InsideDrawing { drawing_id } => !known(drawing_id),
        };
        if gone {
            state.zoom = PipelinesZoom::Overview;
            state.stage.fly(CameraFlight::ZOOM_OUT);
        }
        self.refresh_terminal_tiles(cx);
        self.recompute_v4_preflight(cx);
        cx.notify();
    }

    /// Shows another run of a pipeline: its tab, the state of the blocks and the terminals.
    pub(crate) fn show_pipeline_run_v4(
        &mut self,
        pipeline_id: &str,
        run_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.pipelines_v4
            .shown_runs
            .insert(pipeline_id.to_owned(), run_id.to_owned());
        if let PipelinesZoom::InsidePipeline {
            pipeline_id: shown,
            execution_id,
        } = &mut self.pipelines_v4.zoom
            && shown == pipeline_id
        {
            *execution_id = Some(run_id.to_owned());
        }
        if pipeline_id == IMPLEMENTATION
            && self
                .pulsations
                .read(cx)
                .pulsations
                .iter()
                .any(|pulsation| pulsation.id == run_id)
        {
            self.select_pulsation(run_id.to_owned(), cx);
            // Another tab of this screen is not a trip to Pulsations.
            self.pulsations_v4.wanted = None;
        }
        self.sync_viewing_execution(cx);
        self.refresh_pipelines_v4(cx);
        cx.notify();
    }

    // -------------------------------------------------------------- moving

    /// Opens a pipeline or a drawing with the zoom flight (`N175`).
    pub(crate) fn open_pipeline_in_v4(
        &mut self,
        tile_id: String,
        run: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let kind = self.pipelines_v4.tile(&tile_id).map(|tile| tile.kind);
        self.pipelines_v4.active_tab = PipelinesTab::Canvas;
        self.pipelines_v4.link_mode = None;
        self.drop_pipelines_resource_view();
        if kind == Some(GridTileKind::ArchitectureDrawing) {
            self.remember_open_tab(&tile_id);
            if let Some(id) = tile_id.strip_prefix("drawing:")
                && self.pipelines_core().is_some()
                && self
                    .canvas
                    .active
                    .as_ref()
                    .is_none_or(|active| active.id != id)
            {
                self.canvas.list_collapsed = true;
                self.canvas_action(crate::canvas::CanvasAction::Open(id.to_owned()), cx);
            }
            self.pipelines_v4.frame_drawing = true;
            self.pipelines_v4.zoom = PipelinesZoom::InsideDrawing {
                drawing_id: tile_id,
            };
        } else {
            self.focus_pipeline_in_v4(tile_id, run, cx);
        }
        self.pipelines_v4.stage.fly(CameraFlight::ZOOM_IN);
        cx.notify();
    }

    /// Makes a pipeline the one the screen is about, without moving the camera.
    pub(crate) fn focus_pipeline_in_v4(
        &mut self,
        pipeline_id: String,
        run: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.pipelines_v4.selected_pipeline_id() != Some(pipeline_id.as_str()) {
            self.close_pipeline_dialogs(cx);
        }
        self.remember_open_tab(&pipeline_id);
        let changed =
            run.is_some() && self.pipelines_v4.shown_runs.get(&pipeline_id) != run.as_ref();
        if let Some(run) = &run {
            self.pipelines_v4
                .shown_runs
                .insert(pipeline_id.clone(), run.clone());
        }
        let execution_id = run
            .or_else(|| self.pipelines_v4.shown_runs.get(&pipeline_id).cloned())
            .or_else(|| {
                self.pipelines_v4
                    .tile(&pipeline_id)
                    .and_then(|tile| tile.executions.first())
                    .map(|run| run.execution_id.clone())
            });
        self.pipelines_v4.zoom = PipelinesZoom::InsidePipeline {
            pipeline_id: pipeline_id.clone(),
            execution_id,
        };
        self.pipelines_v4.handoff_started_at = Some(std::time::Instant::now());
        self.agents
            .update(cx, |agents, _| agents.selected_pipeline = Some(pipeline_id));
        self.recompute_v4_preflight(cx);
        self.sync_viewing_execution(cx);
        if changed {
            self.refresh_pipelines_v4(cx);
        }
    }

    fn remember_open_tab(&mut self, id: &str) {
        let tabs = &mut self.pipelines_v4.open_pipeline_tabs;
        if tabs.iter().any(|tab| tab == id) {
            return;
        }
        tabs.push(id.to_owned());
        while tabs.len() > OPEN_TABS {
            tabs.remove(0);
        }
    }

    /// Back to the overview without moving the camera: zooming out by hand already did it.
    pub(crate) fn leave_pipeline_in_v4(&mut self, cx: &mut Context<Self>) {
        self.cancel_active_live_node_edit();
        self.close_pipeline_dialogs(cx);
        self.pipelines_v4.zoom = PipelinesZoom::Overview;
        self.sync_viewing_execution(cx);
    }

    /// Back to the overview with the zoom flight (`N175`, `Esc`).
    pub(crate) fn zoom_out_pipelines_v4(&mut self, cx: &mut Context<Self>) {
        self.leave_pipeline_in_v4(cx);
        self.pipelines_v4.stage.fly(CameraFlight::ZOOM_OUT);
        cx.notify();
    }

    pub(crate) fn fit_pipelines_v4(&mut self, cx: &mut Context<Self>) {
        self.pipelines_v4.fit();
        cx.notify();
    }

    pub(crate) fn close_pipeline_tab_v4(&mut self, id: &str, cx: &mut Context<Self>) {
        self.pipelines_v4.open_pipeline_tabs.retain(|tab| tab != id);
        let shown = match &self.pipelines_v4.zoom {
            PipelinesZoom::Overview => None,
            PipelinesZoom::InsidePipeline { pipeline_id, .. } => Some(pipeline_id),
            PipelinesZoom::InsideDrawing { drawing_id } => Some(drawing_id),
        };
        if shown.is_some_and(|shown| shown == id) {
            self.zoom_out_pipelines_v4(cx);
        }
        cx.notify();
    }

    // -------------------------------------------------------------- jumps (N186, N189)

    /// From a block to another screen, about this agent: its run in Logs, its terminal, or what
    /// it read in the Observatory.
    pub(crate) fn jump_from_block(
        &mut self,
        pipeline_id: &str,
        agent_id: &str,
        view: Option<AppView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = self.dock_agent_of(pipeline_id, agent_id);
        let Some(view) = view else {
            self.focus_agent_in_dock(agent, None, cx);
            self.set_agent_dock_mode(DockMode::Expanded, cx);
            return;
        };
        if view == AppView::Logs
            && let Some(run) = crate::agent_dock_view::agent_runs(self, &agent, cx)
                .into_iter()
                .find_map(|run| run.agent_run_id)
        {
            self.select_log_run(run, cx);
        }
        let name = self
            .pipelines_v4
            .tile(pipeline_id)
            .and_then(|tile| {
                let mut agents = tile.file.as_ref()?.agents.iter();
                agents.find(|known| known.id.as_str() == agent_id)
            })
            .map_or_else(
                || super::blocks::readable_id(agent_id),
                |agent| super::blocks::agent_title(agent).0,
            );
        self.agents
            .update(cx, |agents, _| agents.selected_agent = Some(agent));
        self.dispatch_ui_command(UiCommand::Navigate(view), "pipeline-block", window, cx);
        if view == AppView::Logs {
            self.logs_v4.visit = Some(AppView::Agents);
        }
        if view == AppView::Vault {
            let visit = crate::observatory_v4::Visit {
                pipeline: pipeline_id.to_owned(),
                agent_id: agent_id.to_owned(),
                agent: name,
            };
            self.arrive_in_observatory(visit, window.mouse_position(), cx);
        }
    }

    /// From a pipeline to its runs in Pulsations or its features in the Forge.
    pub(crate) fn jump_from_tile(
        &mut self,
        pipeline_id: &str,
        view: AppView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if view == AppView::Pulsations
            && let Some(run) = self.pipelines_v4.shown_execution(pipeline_id)
        {
            self.arrive_in_pulsations(&run, window.mouse_position());
        }
        if pipeline_id == IMPLEMENTATION
            && let Some(run) = self.pipelines_v4.shown_execution(pipeline_id)
            && self
                .pulsations
                .read(cx)
                .pulsations
                .iter()
                .any(|pulsation| pulsation.id == run)
        {
            self.select_pulsation(run, cx);
        }
        self.dispatch_ui_command(UiCommand::Navigate(view), "pipeline-tile", window, cx);
    }

    /// The agent as the terminal dock knows it. The stages of `Implementation` are the app's own
    /// agents; a pipeline's are its steps.
    pub(crate) fn dock_agent_of(&self, pipeline_id: &str, agent_id: &str) -> AgentIdentifier {
        let fixed = self
            .pipelines_v4
            .tile(pipeline_id)
            .is_some_and(|tile| tile.fixed);
        let role = fixed
            .then(|| {
                let stage = if agent_id == "specification" {
                    "SPECIFICATION".to_owned()
                } else {
                    super::blocks::readable_id(agent_id)
                };
                ikore_core::orchestration::catalog::stage_role(&stage)
            })
            .flatten();
        match role {
            Some(role) => AgentIdentifier::Canonical(role),
            None => AgentIdentifier::PipelineStep {
                pipeline_id: pipeline_id.to_owned(),
                step_id: agent_id.to_owned(),
            },
        }
    }

    /// The terminal of the run on screen: the agent that has the turn, else the last that ran.
    pub(crate) fn show_run_terminal(
        &mut self,
        pipeline_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = self.pipelines_v4.tile(pipeline_id).and_then(|tile| {
            let file = tile.file.as_ref()?;
            let find = |wanted: &[TileUrgency]| {
                file.agents.iter().rev().find(|agent| {
                    tile.node_runtime
                        .get(agent.id.as_str())
                        .and_then(|state| state.urgency)
                        .is_some_and(|urgency| wanted.contains(&urgency))
                })
            };
            find(&[TileUrgency::Failed, TileUrgency::NeedsYou])
                .or_else(|| find(&[TileUrgency::Running]))
                .or_else(|| find(&[TileUrgency::Done]))
                .map(|agent| agent.id.as_str().to_owned())
        });
        if let Some(agent) = agent {
            self.jump_from_block(pipeline_id, &agent, None, window, cx);
        } else {
            self.set_agent_dock_mode(DockMode::Expanded, cx);
        }
    }

    pub(crate) fn select_terminal_tile(&mut self, run_id: &str, cx: &mut Context<Self>) {
        let Some(tile) = self
            .pipelines_v4
            .terminal_tiles
            .iter()
            .find(|tile| tile.run_id == run_id)
            .cloned()
        else {
            return;
        };
        self.pipelines_v4.selected_terminal = Some(run_id.to_owned());
        if self.pipelines_v4.tile(&tile.pipeline_id).is_some() {
            let agent = self.dock_agent_of(&tile.pipeline_id, &tile.agent_id);
            self.focus_agent_in_dock(agent, None, cx);
            self.set_agent_dock_mode(DockMode::Expanded, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_terminal_agent(
        &mut self,
        run_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self
            .pipelines_v4
            .terminal_tiles
            .iter()
            .find(|tile| tile.run_id == run_id)
            .cloned()
        else {
            return;
        };
        if self.pipelines_v4.tile(&tile.pipeline_id).is_none() {
            return;
        }
        self.open_pipeline_in_v4(tile.pipeline_id.clone(), Some(tile.execution_id), cx);
        self.open_v4_agent_inspector(tile.pipeline_id, tile.agent_id, Some(window), cx);
    }

    // -------------------------------------------------------------- runs

    fn say(&mut self, text: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.pipelines_v4.banner_notice = Some((text.into(), is_error));
        cx.notify();
    }

    pub(crate) fn toggle_pipeline_pause(&mut self, run_id: &str, cx: &mut Context<Self>) {
        let paused = self
            .pipelines_v4
            .tiles
            .iter()
            .flat_map(|tile| &tile.executions)
            .any(|run| run.execution_id == run_id && run.paused);
        let Some(core) = self.pipelines_core() else {
            for run in self
                .pipelines_v4
                .tiles
                .iter_mut()
                .flat_map(|tile| &mut tile.executions)
                .filter(|run| run.execution_id == run_id)
            {
                run.paused = !paused;
            }
            cx.notify();
            return;
        };
        let changed = if paused {
            core.persistence().resume_pipeline_execution(run_id)
        } else {
            core.persistence().pause_pipeline_execution(run_id)
        };
        match changed {
            Ok(_) if paused => self.pipelines_v4.banner_notice = None,
            Ok(_) => self.say(
                "The run pauses when the agents that have the turn finish.",
                false,
                cx,
            ),
            Err(error) => self.say(format!("Could not change the run: {error}"), true, cx),
        }
        self.refresh_pipelines_v4(cx);
    }

    /// Stopping a run always asks first (`UF7`).
    pub(crate) fn ask_to_stop_run(&mut self, run_id: &str, cx: &mut Context<Self>) {
        let label = self
            .pipelines_v4
            .tiles
            .iter()
            .find_map(|tile| {
                tile.executions
                    .iter()
                    .find(|run| run.execution_id == run_id)
                    .map(|run| format!("{} {}", tile.title, run.label))
            })
            .unwrap_or_else(|| "this run".into());
        self.pipelines_v4.resource_confirm = Some(ResourceActionConfirm {
            owner_id: run_id.to_owned(),
            label,
            execution_id: Some(run_id.to_owned()),
            process_identity: None,
            subsystem: None,
            action: ResourceConfirmKind::CancelRun,
        });
        // The question shows on this screen, whatever screen the panel was beside.
        if self.active_view() != AppView::Agents {
            self.select_view(AppView::Agents, cx);
        }
        cx.notify();
    }

    pub(crate) fn rerun_pipeline(&mut self, run_id: &str, cx: &mut Context<Self>) {
        let Some(core) = self.pipelines_core() else {
            self.say("The demonstration does not start runs.", false, cx);
            return;
        };
        match core.persistence().rerun_pipeline_execution(run_id, None) {
            Ok(_) => self.say("The pipeline runs again.", false, cx),
            Err(error) => self.say(format!("Could not run it again: {error}"), true, cx),
        }
        self.refresh_pipelines_v4(cx);
    }

    /// "Ask the Companion" on a run: the conversation opens with that run attached (`N134`,
    /// `I49`). `about` is the run's id and name; without a core or a model it goes to the tab.
    pub(crate) fn ask_companion_about_run(
        &mut self,
        about: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((run, label)) = about
            && let Some(project) = self.open_project_id(cx)
        {
            let attachment = Attachment {
                kind: AttachmentKind::Run,
                subject_id: run,
                project_id: project,
                label,
                need_id: None,
                attached_at: chrono::Utc::now().to_rfc3339(),
                resolved_at: None,
            };
            if self.ask_companion_about(attachment, None, None, cx) {
                return;
            }
        }
        self.dispatch_ui_command(
            UiCommand::Navigate(AppView::Chat),
            "panel-run-companion",
            window,
            cx,
        );
    }

    /// Closes what was asked about the pipeline on screen. Nothing the developer wrote is lost.
    pub(crate) fn close_pipeline_dialogs(&mut self, cx: &mut Context<Self>) {
        self.close_staged_edit_v4(cx);
        self.pipelines_v4.run_form = None;
        self.pipelines_v4.would_reformat = None;
    }

    /// One more agent round for a stage that could not pass its checks (`N218`).
    pub(crate) fn retry_editable_candidate(&mut self, cx: &mut Context<Self>) {
        let Some(candidate) = self.pipelines_v4.editable_candidate().cloned() else {
            return;
        };
        let Some(core) = self.pipelines_core() else {
            self.pipelines_v4.editable_candidates.clear();
            self.say("One more round: the agent works on it again.", false, cx);
            return;
        };
        if std::mem::replace(&mut self.pipelines_v4.asking_round, true) {
            return;
        }
        let project = self.open_project_id(cx);
        let runtime = core.runtime_handle().clone();
        cx.spawn(async move |this, cx| {
            let asked = runtime
                .spawn_blocking(move || {
                    core.persistence()
                        .resolve_stage_failure(ResolveStageFailureRequest {
                            checkpoint_id: candidate.checkpoint_id,
                            expected_state_version: candidate.expected_state_version,
                            decision: StageFailureDecision::RetryStage,
                            feedback: None,
                        })
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                })
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            this.update(cx, |model, cx| {
                if model.open_project_id(cx) != project {
                    return;
                }
                model.pipelines_v4.asking_round = false;
                match asked {
                    Ok(()) => model.say("One more round: the agent works on it again.", false, cx),
                    Err(error) => {
                        model.say(format!("Could not start the round: {error}"), true, cx);
                    }
                }
                model.refresh_pipelines_v4(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // -------------------------------------------------------------- links and drawings

    pub(crate) fn toggle_pipeline_link_mode(&mut self, cx: &mut Context<Self>) {
        self.pipelines_v4.link_mode = match self.pipelines_v4.link_mode {
            None => Some(LinkMode::Pick),
            Some(_) => None,
        };
        cx.notify();
    }

    /// The two clicks of a link: who sends, then who starts with it (`N10`).
    pub(crate) fn pick_pipeline_to_link(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(tile) = self.pipelines_v4.tile(id) else {
            return;
        };
        if tile.kind == GridTileKind::ArchitectureDrawing {
            return;
        }
        match self.pipelines_v4.link_mode.clone() {
            Some(LinkMode::Pick) => {
                let sends =
                    tile.fixed || tile.file.as_ref().is_some_and(|file| file.output.is_some());
                if sends && !tile.fixed {
                    self.pipelines_v4.link_mode = Some(LinkMode::From(id.to_owned()));
                } else {
                    let title = tile.title.clone();
                    self.pipelines_v4.link_mode = None;
                    self.say(
                        format!("{title} sends no result when it ends. Give it an output in its file, then link it."),
                        true,
                        cx,
                    );
                }
            }
            Some(LinkMode::From(source)) if source != id => {
                self.pipelines_v4.link_mode = None;
                self.link_pipelines(&source, id, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn link_pipelines(&mut self, source: &str, target: &str, cx: &mut Context<Self>) {
        let Some(tile) = self.pipelines_v4.tile(target) else {
            return;
        };
        let title = tile.title.clone();
        let Some(mut file) = tile.file.clone().filter(|_| tile.is_editable()) else {
            self.say(
                format!("{title} comes with the app and keeps its own trigger."),
                true,
                cx,
            );
            return;
        };
        match &mut file.input {
            PipelineInputPort {
                trigger: PortTrigger::Pipelines { sources, .. },
                ..
            } => {
                if sources.iter().any(|known| known == source) {
                    return;
                }
                sources.push(source.to_owned());
            }
            port @ PipelineInputPort {
                trigger: PortTrigger::Manual,
                ..
            } => {
                port.trigger = PortTrigger::Pipelines {
                    sources: vec![source.to_owned()],
                    join: Default::default(),
                };
            }
            _ => {
                self.say(
                    format!("{title} already starts by itself. Change its trigger in the file before you link it."),
                    true,
                    cx,
                );
                return;
            }
        }
        let target = target.to_owned();
        if self.save_pipeline_file(&target, file, cx) {
            self.pipelines_v4.inter_arrows = load::links_between(&self.pipelines_v4.tiles);
            self.say(
                format!("{title} now starts when the other one ends."),
                false,
                cx,
            );
        }
    }

    pub(crate) fn create_drawing_from_pipelines(&mut self, cx: &mut Context<Self>) {
        if self.pipelines_core().is_none() {
            self.say("The demonstration does not create drawings.", false, cx);
            return;
        }
        self.canvas.list_collapsed = true;
        self.canvas_action(crate::canvas::CanvasAction::New, cx);
        self.pipelines_v4.open_new_drawing = true;
        cx.notify();
    }

    /// Frames the drawing that was just opened, once its editor was measured: the flight into the
    /// tile ends looking at the whole of it.
    pub(crate) fn frame_opened_drawing(&mut self, cx: &mut Context<Self>) {
        let measured = f32::from(self.canvas.bounds.get().size.width) > 1.0;
        if self.pipelines_v4.frame_drawing && !self.canvas.busy && measured {
            self.pipelines_v4.frame_drawing = false;
            self.fit_canvas(cx);
        } else if self.pipelines_v4.frame_drawing {
            cx.notify();
        }
    }

    /// Opens the drawing the developer just created once the library has it.
    pub(crate) fn follow_new_drawing(&mut self, cx: &mut Context<Self>) {
        if !self.pipelines_v4.open_new_drawing || self.canvas.busy {
            return;
        }
        let Some(active) = &self.canvas.active else {
            return;
        };
        let id = format!("drawing:{}", active.id);
        if self.pipelines_v4.tile(&id).is_some() {
            self.pipelines_v4.open_new_drawing = false;
            self.open_pipeline_in_v4(id, None, cx);
        } else if self.pipelines_v4.load_task.is_none() {
            self.refresh_pipelines_v4(cx);
        }
    }

    // -------------------------------------------------------------- what other parts read

    /// The name of a project as the sidebar shows it, and its branch when it is the open one.
    pub(crate) fn sidebar_project_name(
        &self,
        project_id: &str,
        cx: &gpui::App,
    ) -> (String, Option<String>) {
        let name = self
            .projects_sidebar
            .projects
            .iter()
            .find(|entry| entry.project.id == project_id)
            .map(|entry| entry.project.name.clone())
            .unwrap_or_else(|| "Other work".into());
        let branch = self
            .projects_sidebar
            .branches_by_project
            .get(project_id)
            .and_then(|branches| branches.iter().find(|branch| branch.active))
            .map(|branch| branch.name.clone())
            .or_else(|| {
                (self.open_project_id(cx).as_deref() == Some(project_id))
                    .then(|| self.active_branch_name(cx))
                    .flatten()
            });
        (name, branch)
    }

    /// A run as the sidebar names it: title and number, state and elapsed time.
    pub(crate) fn sidebar_run_name(
        &self,
        run_id: &str,
        fallback: &str,
    ) -> (String, TileUrgency, Option<String>) {
        let session = self
            .projects_sidebar
            .projects
            .iter()
            .flat_map(|entry| &entry.sessions)
            .find(|session| session.id == run_id);
        match session.and_then(|session| Some((session, session.run.as_ref()?))) {
            Some((session, run)) => (
                format!("{} #{}", session.title, run.number),
                load::urgency_of(session.status),
                crate::time::elapsed_since(&run.started_at),
            ),
            None => (fallback.to_owned(), TileUrgency::Running, None),
        }
    }

    /// The account closest to its limit: name, percent used and when it is back.
    pub(crate) fn tightest_quota(&self, _cx: &gpui::App) -> Option<(String, f64, Option<String>)> {
        let overview = self.quota.overview.as_ref()?;
        let (quota, window) =
            crate::quota_bar::worst_window(&self.quota, overview, chrono::Utc::now())?;
        // Antigravity has two quotas, and only the one of its own models is on its ring.
        let name = match &window.scope {
            Some(group) if !group.to_ascii_lowercase().starts_with("gemini") => {
                format!("{} · {group}", quota.backend.label())
            }
            _ => quota.backend.label().to_owned(),
        };
        Some((
            name,
            window.used_percent,
            window
                .resets_at
                .filter(|_| window.used_percent >= 100.0)
                .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string()),
        ))
    }

    /// `(free, total)` bytes of the disk the open project is on, measured with the resources.
    pub(crate) fn free_disk(&self) -> Option<(u64, u64)> {
        self.pipelines_v4.disk
    }

    /// Measures again every two seconds while the `Resources` tab is open (`I39`).
    pub(crate) fn schedule_resource_tick(&mut self, cx: &mut Context<Self>) {
        if self.pipelines_v4.resource_tick.is_some()
            || self.pipelines_v4.active_tab != PipelinesTab::Resources
            || self.pipelines_core().is_none()
        {
            return;
        }
        self.pipelines_v4.resource_tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RESOURCE_TICK).await;
                let go_on = this.update(cx, |model, cx| {
                    let open = model.active_view() == AppView::Agents
                        && model.pipelines_v4.active_tab == PipelinesTab::Resources;
                    if open {
                        model.sample_pipeline_resources(cx);
                    } else {
                        model.pipelines_v4.resource_tick = None;
                    }
                    open
                });
                if !go_on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }
}

impl super::PipelinesV4State {
    /// The paused stage the developer may edit and approve in the run on screen. Another run that
    /// waits is never offered in its place.
    pub(crate) fn editable_candidate(&self) -> Option<&EditableCandidate> {
        match self.shown_execution(IMPLEMENTATION) {
            Some(shown) => self
                .editable_candidates
                .iter()
                .find(|candidate| candidate.pulsation_id == shown),
            None => self.editable_candidates.first(),
        }
    }

    /// The run a pipeline shows: the one chosen, else its newest.
    pub(crate) fn shown_execution(&self, pipeline_id: &str) -> Option<String> {
        if let PipelinesZoom::InsidePipeline {
            pipeline_id: shown,
            execution_id: Some(run),
        } = &self.zoom
            && shown == pipeline_id
        {
            return Some(run.clone());
        }
        self.shown_runs.get(pipeline_id).cloned().or_else(|| {
            self.tile(pipeline_id)?
                .executions
                .first()
                .map(|run| run.execution_id.clone())
        })
    }

    /// The pipeline of the run on screen, marked in the overview.
    pub(crate) fn current_pipeline(&self) -> Option<&str> {
        self.selected_pipeline_id().or_else(|| {
            self.tiles
                .iter()
                .filter(|tile| tile.has_run())
                .find(|tile| tile.urgency == TileUrgency::Running)
                .map(|tile| tile.id.as_str())
        })
    }
}
