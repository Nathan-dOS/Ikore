//! What the developer changes on the `Pipelines` screen: definitions, agents, instructions,
//! personal skills, the files of a paused stage and the processes that run.

use std::collections::HashMap;

use gpui::{AppContext as _, Context, Window};
use ikore_contracts::custom_pipeline::{StepAgent, StepTransport};
use ikore_contracts::identity::AgentId;
use ikore_contracts::loop_contract::{LoopConfigV1, LoopSessionMode, LoopTriggersV1};
use ikore_contracts::pipeline_file::{
    AgentBlockV1, AgentCheckpointV1, AgentLinkV1, AgentPermissionsV1, LinkKind, PathScopeV1,
    PipelineFileV1,
};
use ikore_core::host::resources::{SubsystemRestartOutcome, TerminationOutcome};
use ikore_core::orchestration::catalog::STAGES;
use ikore_core::persistence_service::{
    CancelPulsationJobsRequest, EditAndApproveStagedCandidateRequest, StagedCandidateFile,
    StagedFileEdit,
};
use ikore_core::pipeline_files::registry::{
    DefinitionChangeOutcome, DefinitionState, DefinitionStorage, SavePipelineDefinitionOutcome,
    SavePipelineDefinitionRequest, definition_relative_path,
};
use ikore_core::pipeline_files::{
    AddGenericOutcome, AddGenericRequest, NodeEditSaved, NodeEditStart, parse_pipeline_file,
    serialize_pipeline_yaml,
};
use ikore_core::terminals::{TerminalEvent, TerminalRun, TerminalRunStatus};

use super::{
    AgentInstructionsEditor, GridTileKind, IMPLEMENTATION, PendingReformat, PipelineTileEntry,
    PipelinesLocalLayout, PipelinesTab, PipelinesZoom, ResourceActionConfirm, ResourceConfirmKind,
    SkillsChestStore, StagedEditApproveState, TerminalTileEntry, TileUrgency, UnsavedFile,
    WouldReformatPrompt, build_simple_pipeline_file, check_instructions_utf8_limits,
    detect_write_scope_overlaps, evaluate_preflight,
};
use crate::agents::AgentIdentifier;
use crate::app_model::AppModel;
use crate::text_input::NativeTextInput;
use crate::work_panel::AgentInspectorTab;

/// Runs listed for each agent in `Terminals`, and lines kept of each.
const TERMINALS_PER_AGENT: usize = 2;
const TERMINAL_LINES: usize = 24;

/// How writing a definition ended.
enum Written {
    /// It is in the file of this id: a default is saved under the id of its copy.
    Saved(String),
    /// The developer has to accept the standard form first (`F28-Q56`).
    Asked,
    Refused(String),
}

pub(super) fn copy_id_for_builtin(id: &str) -> String {
    if let Some(suffix) = id.strip_prefix("builtin:") {
        format!("{suffix}-copy")
    } else {
        id.to_string()
    }
}

pub(super) fn builtin_id_for_copy(id: &str) -> Option<String> {
    let base = id.strip_suffix("-copy")?;
    let candidate = format!("builtin:{base}");
    if matches!(
        candidate.as_str(),
        "builtin:star-repair"
            | "builtin:sky-chart"
            | "builtin:notes"
            | "builtin:create-feature"
            | "builtin:sky-summary"
            | "builtin:architecture-portrait"
    ) {
        Some(candidate)
    } else {
        None
    }
}

fn urgency_from_terminal_status(status: TerminalRunStatus) -> TileUrgency {
    match status {
        TerminalRunStatus::Running | TerminalRunStatus::Starting | TerminalRunStatus::Queued => {
            TileUrgency::Running
        }
        TerminalRunStatus::AwaitingFallback => TileUrgency::NeedsYou,
        TerminalRunStatus::Completed => TileUrgency::Done,
        TerminalRunStatus::Failed | TerminalRunStatus::Interrupted => TileUrgency::Failed,
        TerminalRunStatus::Cancelled => TileUrgency::Idle,
    }
}

impl AppModel {
    /// Hydrates local-only layout (`N182`) and personal Skills Chest (`4B` §4.1) from `runtime_settings`.
    pub(crate) fn hydrate_pipelines_v4_local_state(&mut self, cx: &gpui::App) {
        if let Some(raw_chest) = self.read_ui_preference(SkillsChestStore::PREFERENCE_KEY)
            && let Some(chest) = SkillsChestStore::from_json_str(&raw_chest)
        {
            self.pipelines_v4.skills_chest = chest;
        }
        if let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
            && let Some(raw_layout) =
                self.read_ui_preference(&PipelinesLocalLayout::preference_key(&project_id))
            && let Some(layout) = PipelinesLocalLayout::from_json_str(&raw_layout)
        {
            self.pipelines_v4.layout = layout;
        }
    }

    /// Persists developer-local grid/canvas positions to `runtime_settings` (`N182`, never repo YAML).
    pub(crate) fn persist_pipelines_local_layout(&self, cx: &gpui::App) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        if let Some(json) = self.pipelines_v4.layout.to_json_string() {
            self.persist_ui_preference(&PipelinesLocalLayout::preference_key(&project_id), &json);
        }
    }

    /// Persists the developer's personal Skills Chest to `runtime_settings` (`4B` §4.1, never repo YAML).
    pub(crate) fn persist_skills_chest(&self) {
        if let Some(json) = self.pipelines_v4.skills_chest.to_json_string() {
            self.persist_ui_preference(SkillsChestStore::PREFERENCE_KEY, &json);
        }
    }

    /// Drops any active detailed `ResourceView` subscriber (`I39`).
    pub(crate) fn drop_pipelines_resource_view(&mut self) {
        self.pipelines_v4.resource_view_guard = None;
        self.pipelines_v4.resource_confirm = None;
    }

    /// Cancels any open live `pipeline_node_edits` lock (`H3`) so an execution is never stranded.
    pub(crate) fn cancel_active_live_node_edit(&mut self) {
        let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() else {
            return;
        };
        if let (Some(core), Some(exec_id)) = (self.core.as_ref(), ed.live_edit_execution_id.take())
        {
            let _ = core.persistence().cancel_node_edit(&exec_id, &ed.agent_id);
        }
        ed.live_edit_scope = None;
    }

    /// Explicitly opens a live node edit lock for the active execution (`N8`, `N9`, `H3`).
    pub(crate) fn begin_live_node_edit_v4(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let PipelinesZoom::InsidePipeline {
            execution_id: Some(exec_id),
            ..
        } = self.pipelines_v4.zoom.clone()
        else {
            return;
        };
        let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() else {
            return;
        };
        match core.persistence().begin_node_edit(&exec_id, &ed.agent_id) {
            Ok(scope) => {
                if matches!(
                    scope,
                    NodeEditStart::ThisExecution | NodeEditStart::OnlyOnRerun { .. }
                ) {
                    ed.live_edit_execution_id = Some(exec_id);
                }
                ed.live_edit_scope = Some(scope);
            }
            Err(err) => {
                ed.feedback = Some((format!("Could not lock step for live edit: {err}"), true));
            }
        }
        cx.notify();
    }

    /// Releases an explicitly opened live node edit lock without saving (`H3`).
    pub(crate) fn cancel_live_node_edit_v4(&mut self, cx: &mut Context<Self>) {
        self.cancel_active_live_node_edit();
        if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
            ed.feedback = Some(("Released live execution edit lock.".into(), false));
        }
        cx.notify();
    }

    /// Clears everything that belongs to a project when another one opens (`H6.3`, `I39`). The
    /// personal skills and the tab on screen stay.
    pub(crate) fn reset_pipelines_v4_for_project_switch(&mut self, cx: &mut Context<Self>) {
        self.cancel_active_live_node_edit();
        self.close_staged_edit_v4(cx);
        self.drop_pipelines_resource_view();
        let old = std::mem::replace(&mut self.pipelines_v4, super::PipelinesV4State::new(cx));
        let state = &mut self.pipelines_v4;
        state.active_tab = old.active_tab;
        state.skills_chest = old.skills_chest;
        state.stage = old.stage;
        state.stage.reset();
        state.staged_drafts = old.staged_drafts;
        self.hydrate_pipelines_v4_local_state(cx);
    }

    /// Follows the tab on screen: measuring only happens while `Resources` is open (`N179`,
    /// `I39`).
    pub(crate) fn select_pipelines_tab(&mut self, tab: PipelinesTab, cx: &mut Context<Self>) {
        self.pipelines_v4.active_tab = tab;
        self.pipelines_v4.link_mode = None;
        match tab {
            PipelinesTab::Canvas => self.drop_pipelines_resource_view(),
            PipelinesTab::Terminals => {
                self.drop_pipelines_resource_view();
                self.refresh_terminal_tiles(cx);
            }
            PipelinesTab::Resources => self.open_pipelines_resource_view(cx),
        }
        cx.notify();
    }

    /// Starts measuring what the app's processes use (`I39`).
    pub(crate) fn open_pipelines_resource_view(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.pipelines_core() else {
            return;
        };
        if self.pipelines_v4.resource_view_guard.is_none() {
            self.pipelines_v4.resource_view_guard = Some(core.persistence().open_resource_view());
        }
        self.sample_pipeline_resources(cx);
        self.schedule_resource_tick(cx);
    }

    /// Measures once, off the interface thread.
    pub(crate) fn sample_pipeline_resources(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.pipelines_core() else {
            return;
        };
        let root = self.workspace.read(cx).root_path.clone();
        let runtime = core.runtime_handle().clone();
        cx.spawn(async move |this, cx| {
            let measured = runtime
                .spawn_blocking(move || {
                    let persistence = core.persistence();
                    (
                        persistence.sample_resources_detailed(),
                        root.and_then(|root| {
                            persistence.disk_space(std::path::Path::new(root.as_ref()))
                        }),
                    )
                })
                .await;
            let Ok((snapshot, disk)) = measured else {
                return;
            };
            this.update(cx, |model, cx| {
                let state = &mut model.pipelines_v4;
                state.disk = disk;
                if let Some(snapshot) = snapshot {
                    state.cli_active_units = snapshot.light.active_cli_units;
                    state.cli_cap = snapshot.light.global_cli_cap;
                    state.resource_snapshot = Some((*snapshot).clone());
                    model.refresh_terminal_tiles(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The terminals of every agent that works or just worked, by run (`N164`).
    pub(crate) fn refresh_terminal_tiles(&mut self, cx: &mut Context<Self>) {
        if self.pipelines_v4.demo {
            return;
        }
        let Some(snapshot) = self.agents.read(cx).snapshot.clone() else {
            return;
        };
        let (project, _) = self
            .open_project_id(cx)
            .map(|id| self.sidebar_project_name(&id, cx))
            .unwrap_or_default();
        let mut tiles = Vec::new();
        let mut add = |runs: &[TerminalRun],
                       events: &[TerminalEvent],
                       pipeline_id: &str,
                       agent_id: &str,
                       label: &str| {
            for run in runs.iter().take(TERMINALS_PER_AGENT) {
                tiles.push(self.terminal_tile(
                    run,
                    events,
                    &project,
                    (pipeline_id, agent_id, label),
                ));
            }
        };
        for agent in &snapshot.agents {
            let role = agent.config.agent_role;
            let stage = STAGES
                .iter()
                .find(|(_, _, stage_role)| *stage_role == role)
                .map(|(_, stage, _)| stage.to_ascii_lowercase());
            let id = stage.unwrap_or_else(|| role.as_str().replace('_', "-"));
            add(
                &agent.recent_runs,
                &agent.recent_events,
                IMPLEMENTATION,
                &id,
                &super::blocks::readable_id(&id),
            );
        }
        for slot in &snapshot.automation_slots {
            // A stage verifier belongs to the stage it checks, not to a pipeline of its own.
            let (pipeline, agent) = match AgentIdentifier::from_automation_slot(&slot.slot.id) {
                Some(AgentIdentifier::PipelineStep {
                    pipeline_id,
                    step_id,
                }) => (pipeline_id, step_id),
                _ => (IMPLEMENTATION.to_owned(), slot.slot.id.clone()),
            };
            add(
                &slot.recent_runs,
                &slot.recent_events,
                &pipeline,
                &agent,
                &slot.slot.label,
            );
        }
        for slot in &snapshot.free_form_slots {
            add(
                &slot.recent_runs,
                &slot.recent_events,
                "",
                &slot.slot.id,
                &slot.slot.label,
            );
        }
        tiles.sort_by_key(|tile| tile.urgency);
        self.pipelines_v4.terminal_tiles = tiles;
        cx.notify();
    }

    fn terminal_tile(
        &self,
        run: &TerminalRun,
        events: &[TerminalEvent],
        project: &str,
        (pipeline_id, agent_id, label): (&str, &str, &str),
    ) -> TerminalTileEntry {
        let state = &self.pipelines_v4;
        let tile = state.tile(pipeline_id);
        let owner = run
            .pulsation_id
            .clone()
            .or_else(|| {
                tile.and_then(|tile| tile.executions.first())
                    .map(|run| run.execution_id.clone())
            })
            .unwrap_or_else(|| run.id.clone());
        let title = tile.map_or(label, |tile| tile.title.as_str());
        let (execution_label, _, elapsed) = self.sidebar_run_name(&owner, title);
        let block = tile.and_then(|tile| {
            tile.file
                .as_ref()?
                .agents
                .iter()
                .find(|agent| agent.id.as_str() == agent_id)
        });
        let (agent_name, role) =
            block.map_or_else(|| (label.to_owned(), None), super::blocks::agent_title);
        let mut lines: Vec<String> = events
            .iter()
            .rev()
            .filter(|event| event.run_id == run.id)
            .flat_map(|event| event.content.lines().rev())
            .map(str::trim_end)
            .filter(|line| !line.trim().is_empty())
            .take(TERMINAL_LINES)
            .map(|line| line.chars().take(240).collect())
            .collect();
        lines.reverse();
        let urgency = urgency_from_terminal_status(run.status);
        let usage = state.resource_snapshot.as_ref().and_then(|snapshot| {
            let owner_id = format!("terminal:{}", run.id);
            let owner = snapshot
                .light
                .owners
                .iter()
                .find(|owner| owner.owner_id == owner_id)?;
            Some((owner.cpu_percent as f32, owner.working_set_bytes))
        });
        TerminalTileEntry {
            run_id: run.id.clone(),
            execution_id: owner,
            execution_label,
            project: project.to_owned(),
            elapsed: elapsed.or_else(|| {
                crate::time::elapsed_since(run.started_at.as_deref().unwrap_or(&run.created_at))
            }),
            background: block.is_none() && !pipeline_id.is_empty(),
            pipeline_id: pipeline_id.to_owned(),
            agent_id: agent_id.to_owned(),
            agent_name,
            role: role.unwrap_or_default(),
            model: run
                .observed_model
                .clone()
                .or_else(|| run.model.clone())
                .or_else(|| run.backend.map(|backend| backend.as_str().to_owned()))
                .unwrap_or_default(),
            urgency,
            status_label: super::run_panel::state_text(urgency).to_owned(),
            lines,
            usage,
        }
    }

    /// Checks what could stop the pipeline on screen before it runs (`4B` §4.3).
    pub(crate) fn recompute_v4_preflight(&mut self, cx: &gpui::App) {
        let state = &self.pipelines_v4;
        let file = state
            .selected_pipeline_id()
            .and_then(|id| state.tile(id))
            .filter(|tile| !tile.fixed)
            .and_then(|tile| tile.file.clone());
        let quota = self.tightest_quota(cx).map(|(_, used, _)| used);
        self.pipelines_v4.preflight_items = file
            .map(|file| {
                evaluate_preflight(
                    &file,
                    &self.pipelines_v4.allowed_models,
                    quota,
                    self.pipelines_v4.cli_active_units,
                    self.pipelines_v4.cli_cap,
                    self.inspected_branch.is_some(),
                    true,
                )
            })
            .unwrap_or_default();
    }

    /// Shows the demonstration of another branch (`N49`), or of the active one.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn show_demo_branch(&mut self) {
        let branch = self.inspected_branch.clone();
        if branch.is_none() && !self.pipelines_v4.demo_on_branch {
            return;
        }
        self.pipelines_v4.demo_on_branch = branch.is_some();
        let mut files = branch
            .as_deref()
            .map(super::demo::branch_files)
            .unwrap_or_default();
        let mut tiles = super::demo::tiles();
        if branch.is_some() {
            for tile in &mut tiles {
                tile.executions.clear();
                tile.node_runtime.clear();
                let file = files.remove(&tile.id).or_else(|| tile.file.clone());
                super::load::show_branch_file(tile, file, None);
            }
        }
        self.pipelines_v4.tiles = tiles;
    }

    /// The runs of the demonstration, open in the dock.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn show_demo_runs_in_dock(&mut self, runs: &[TerminalRun], cx: &mut Context<Self>) {
        for run in runs {
            if let Some(agent) = AgentIdentifier::from_automation_slot(&run.slot_id) {
                self.focus_agent_in_dock(agent, Some(run.id.clone()), cx);
            }
        }
    }

    /// Swaps a tile into `(target_col, target_row)` in the overview grid (`R3`) and persists locally (`N182`).
    pub(crate) fn swap_pipelines_tile_cell(
        &mut self,
        tile_id: &str,
        target_col: usize,
        target_row: usize,
        cx: &mut Context<Self>,
    ) {
        let all_ids: Vec<String> = self
            .pipelines_v4
            .tiles
            .iter()
            .map(|t| t.id.clone())
            .collect();
        self.pipelines_v4
            .layout
            .swap_tile_cell(&all_ids, tile_id, target_col, target_row, 3);
        self.persist_pipelines_local_layout(cx);
        cx.notify();
    }

    /// Creates a pipeline in `.ikore/pipelines/`, ready to edit, and opens it (`M5.1`).
    pub(crate) fn create_new_v4_pipeline(&mut self, cx: &mut Context<Self>) {
        if self.refuse_on_other_branch(cx) {
            return;
        }
        let number = (1..)
            .find(|n| {
                self.pipelines_v4
                    .tile(&format!("custom-pipeline-{n}"))
                    .is_none()
            })
            .unwrap_or(1);
        let id = format!("custom-pipeline-{number}");
        let title = format!("Custom pipeline {number}");
        let file = build_simple_pipeline_file(
            &title,
            vec![
                mk_agent(
                    "plan",
                    "Plan",
                    "codex",
                    "gpt-5.4",
                    "Read the request and write the steps to take.",
                    &[],
                    false,
                    None,
                    &[],
                ),
                mk_agent(
                    "work",
                    "Work",
                    "codex",
                    "gpt-5.4",
                    "Do the planned work and say how it was checked.",
                    &["src"],
                    true,
                    None,
                    &[],
                ),
            ],
            vec![mk_link("plan", "work", LinkKind::Forward, None)],
            Vec::new(),
            vec![AgentId::try_from("plan".to_string()).expect("valid static id")],
            Vec::new(),
        );
        self.pipelines_v4.tiles.push(PipelineTileEntry {
            id: id.clone(),
            title: title.clone(),
            kind: GridTileKind::UserPipeline,
            storage: DefinitionStorage::Repository,
            state: DefinitionState::Valid,
            content_sha256: String::new(),
            urgency: TileUrgency::Idle,
            header_badge: "never ran".into(),
            changed_on_branch: false,
            is_default_copy: false,
            fixed: false,
            file: Some(file.clone()),
            problems: Vec::new(),
            node_runtime: HashMap::new(),
            executions: Vec::new(),
            drawing: None,
        });
        if self.save_pipeline_file(&id, file, cx) {
            self.pipelines_v4.banner_notice = Some((
                format!("{title} was created in .ikore/pipelines/{id}.yaml."),
                false,
            ));
            self.open_pipeline_in_v4(id, None, cx);
        } else {
            self.pipelines_v4.tiles.retain(|tile| tile.id != id);
        }
    }

    /// Another branch is shown to be read (`N49`): an edit there says why it does nothing.
    fn refuse_on_other_branch(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(branch) = self.inspected_branch.clone() else {
            return false;
        };
        self.pipelines_v4.banner_notice = Some((
            format!("You are looking at {branch}. Go back to your branch to change pipelines."),
            true,
        ));
        cx.notify();
        true
    }

    /// Adds an agent right after the last block and opens it (`N160`, `M5.2`). It reaches the
    /// file when the developer saves its instructions.
    pub(crate) fn add_agent_to_v4_pipeline(&mut self, pipeline_id: &str, cx: &mut Context<Self>) {
        if self.refuse_on_other_branch(cx) {
            return;
        }
        let Some(mut file) = self
            .pipelines_v4
            .tile(pipeline_id)
            .filter(|tile| tile.is_editable())
            .and_then(|tile| tile.file.clone())
        else {
            return;
        };
        let number = (file.agents.len() + 1..)
            .find(|n| {
                let id = format!("agent-{n}");
                file.agents.iter().all(|agent| agent.id.as_str() != id)
            })
            .unwrap_or(1);
        let id = format!("agent-{number}");
        let place = self.pipelines_v4.layout.spawn_ahead_pos(pipeline_id, &file);
        let previous = file.agents.last().map(|agent| agent.id.as_str().to_owned());
        file.agents.push(mk_agent(
            &id,
            &format!("Agent {number}"),
            "codex",
            "gpt-5.4",
            "Say how this step always works. What each run is about arrives with the run.",
            &[],
            false,
            None,
            &[],
        ));
        // The result goes on as text: a named artifact would need its type in the file.
        if let Some(previous) = previous {
            file.links
                .push(mk_link(&previous, &id, LinkKind::Forward, None));
        }
        if let Some(tile) = self.pipelines_v4.tile_mut(pipeline_id) {
            tile.file = Some(file.clone());
            let base_sha256 = tile.content_sha256.clone();
            self.pipelines_v4
                .unsaved_files
                .insert(pipeline_id.to_owned(), UnsavedFile { file, base_sha256 });
        }
        self.pipelines_v4
            .layout
            .set_node_pos(pipeline_id, &id, place);
        self.persist_pipelines_local_layout(cx);
        self.open_v4_agent_inspector(pipeline_id.to_owned(), id, None, cx);
        // The new block is not in the file yet, so its instructions already count as a change.
        if let Some(editor) = self.pipelines_v4.instructions_editor.as_mut() {
            editor.original_text.clear();
            editor.feedback = Some((
                "New agent. Review its instructions and save to write it to the file.".into(),
                false,
            ));
        }
        cx.notify();
    }

    /// Opens an agent in the right panel, next to the ones already open (`N174`, `N161`).
    pub(crate) fn open_v4_agent_inspector(
        &mut self,
        pipeline_id: String,
        agent_id: String,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some((name, tab, instructions)) =
            self.pipelines_v4.tile(&pipeline_id).and_then(|tile| {
                let block = tile
                    .file
                    .as_ref()?
                    .agents
                    .iter()
                    .find(|agent| agent.id.as_str() == agent_id)?;
                let run = tile.node_runtime.get(&agent_id);
                let (label, role) = super::blocks::agent_title(block);
                Some((
                    label.clone(),
                    AgentInspectorTab {
                        key: format!("v4:{pipeline_id}:{agent_id}"),
                        label,
                        role: role.unwrap_or_else(|| tile.title.clone()),
                        status: run.map(|run| run.status_label.clone()).unwrap_or_default(),
                        model: super::blocks::model_label(block),
                        summary: run.map(|run| run.summary.clone()).unwrap_or_default(),
                    },
                    block.instructions.clone(),
                ))
            })
        else {
            return;
        };
        self.pipelines_v4.selected_node = Some((pipeline_id.clone(), agent_id.clone()));
        self.work_panel.open_agent_tab(tab);
        if let Some(window) = window.as_deref() {
            self.make_room_for_work_panel(window, cx);
        }
        self.set_context_rail_collapsed(false, cx);
        self.edit_agent_in_panel(pipeline_id, agent_id, name, instructions, cx);
        if let Some(window) = window {
            window.refresh();
        }
        cx.notify();
    }

    /// Puts an agent's instructions in the editor of the panel. The draft of the agent that was
    /// there is kept (`M2`), and a run is never held for an edit nobody asked for (`H3`).
    fn edit_agent_in_panel(
        &mut self,
        pipeline_id: String,
        agent_id: String,
        name: String,
        instructions: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = self.pipelines_v4.instructions_editor.as_ref() {
            if open.pipeline_id == pipeline_id && open.agent_id == agent_id {
                return;
            }
            let text = open.input.read(cx).value().to_string();
            if text != open.original_text {
                let key = (open.pipeline_id.clone(), open.agent_id.clone());
                self.pipelines_v4.draft_instructions.insert(key, text);
            }
        }
        self.cancel_active_live_node_edit();
        let draft = self
            .pipelines_v4
            .draft_instructions
            .get(&(pipeline_id.clone(), agent_id.clone()))
            .cloned()
            .unwrap_or_else(|| instructions.clone());
        self.pipelines_v4.instructions_editor = Some(AgentInstructionsEditor::new(
            pipeline_id,
            agent_id,
            name,
            instructions,
            draft,
            cx,
        ));
    }

    /// Saves the instructions in the editor (`4B` §4.1): the size limits and the write scopes are
    /// checked first and the draft is never cut.
    pub(crate) fn save_v4_agent_instructions(
        &mut self,
        allow_reformat: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = self.pipelines_v4.instructions_editor.as_ref() else {
            return false;
        };
        let (pipeline_id, agent_id) = (editor.pipeline_id.clone(), editor.agent_id.clone());
        let draft = editor.input.read(cx).value().to_string();
        let live_run = editor.live_edit_execution_id.clone();
        let Some(mut file) = self
            .pipelines_v4
            .tile(&pipeline_id)
            .filter(|tile| tile.is_editable())
            .and_then(|tile| tile.file.clone())
        else {
            return false;
        };
        let refusal = if self.inspected_branch.is_some() {
            Some("You are looking at another branch. Go back to yours before you save.".to_owned())
        } else {
            check_instructions_utf8_limits(&draft, Some(&file), &agent_id).error
        };
        if let Some(refusal) = refusal {
            return self.refuse_instructions(refusal, cx);
        }
        let Some(block) = file
            .agents
            .iter_mut()
            .find(|agent| agent.id.as_str() == agent_id)
        else {
            return false;
        };
        // A refresh brought another text for this agent while the developer was writing.
        let on_file = block.instructions.clone();
        let moved = self
            .pipelines_v4
            .instructions_editor
            .as_ref()
            .is_some_and(|editor| {
                !editor.original_text.is_empty() && editor.original_text != on_file
            });
        if moved && on_file != draft {
            if let Some(editor) = self.pipelines_v4.instructions_editor.as_mut() {
                editor.original_text = on_file;
            }
            return self.refuse_instructions(
                "These instructions changed in the file while you were writing. Save again to put yours in their place."
                    .into(),
                cx,
            );
        }
        block.instructions = draft.clone();
        let block = block.clone();
        if let Some(overlap) = detect_write_scope_overlaps(&file).first() {
            return self.refuse_instructions(
                format!("Two agents would write the same files. {}", overlap.reason),
                cx,
            );
        }

        let saved_as = match self.write_definition(
            &pipeline_id,
            file,
            PendingReformat::Instructions,
            allow_reformat,
            cx,
        ) {
            Written::Saved(id) => id,
            Written::Asked => return false,
            Written::Refused(why) => return self.refuse_instructions(why, cx),
        };
        if let (Some(core), Some(run)) = (self.pipelines_core(), live_run) {
            match core.persistence().save_node_edit(&run, block) {
                Ok(NodeEditSaved::Invalid { problems }) => {
                    let why = problems.first().map_or_else(
                        || "The run did not accept the change.".to_owned(),
                        |problem| problem.message.clone(),
                    );
                    self.pipelines_v4.yaml_problems = Some((pipeline_id.clone(), problems));
                    return self.refuse_instructions(why, cx);
                }
                Ok(NodeEditSaved::ThisExecution { .. } | NodeEditSaved::OnlyOnRerun { .. }) => {
                    if let Some(editor) = self.pipelines_v4.instructions_editor.as_mut() {
                        editor.live_edit_execution_id = None;
                        editor.live_edit_scope = None;
                    }
                }
                Err(error) => {
                    return self.refuse_instructions(
                        format!("The file was saved, but the run kept the old version: {error}"),
                        cx,
                    );
                }
            }
        }
        let copied = saved_as != pipeline_id;
        for id in [pipeline_id, saved_as] {
            self.pipelines_v4
                .draft_instructions
                .remove(&(id, agent_id.clone()));
        }
        if let Some(editor) = self.pipelines_v4.instructions_editor.as_mut() {
            editor.original_text.clone_from(&draft);
            editor.last_observed_text = draft;
            editor.cached_size_check = None;
            editor.undo_stack.clear();
            editor.feedback = Some((
                if copied {
                    "Saved to your project's own copy. The default stays as it was: Restore brings it back."
                } else {
                    "Instructions saved."
                }
                .into(),
                false,
            ));
        }
        cx.notify();
        true
    }

    fn refuse_instructions(&mut self, why: String, cx: &mut Context<Self>) -> bool {
        if let Some(editor) = self.pipelines_v4.instructions_editor.as_mut() {
            editor.feedback = Some((why, true));
        }
        cx.notify();
        false
    }

    /// Saves a whole definition and says on the canvas when it could not.
    pub(crate) fn save_pipeline_file(
        &mut self,
        pipeline_id: &str,
        file: PipelineFileV1,
        cx: &mut Context<Self>,
    ) -> bool {
        let pending = PendingReformat::File(Box::new(file.clone()));
        match self.write_definition(pipeline_id, file, pending, false, cx) {
            Written::Saved(_) => true,
            Written::Asked => false,
            Written::Refused(why) => {
                self.pipelines_v4.banner_notice = Some((why, true));
                cx.notify();
                false
            }
        }
    }

    /// Writes a definition to the repository. A default becomes the project's own copy (`H5`),
    /// and a file with comments or its own order is only rewritten after asking (`F28-Q56`).
    fn write_definition(
        &mut self,
        pipeline_id: &str,
        file: PipelineFileV1,
        pending: PendingReformat,
        allow_reformat: bool,
        cx: &mut Context<Self>,
    ) -> Written {
        let (Some(core), Some(project_id)) = (self.pipelines_core(), self.open_project_id(cx))
        else {
            if let Some(tile) = self.pipelines_v4.tile_mut(pipeline_id) {
                tile.is_default_copy |= tile.kind == GridTileKind::DefaultPipeline;
                tile.file = Some(file);
            }
            self.pipelines_v4.unsaved_files.remove(pipeline_id);
            return Written::Saved(pipeline_id.to_owned());
        };
        let yaml = match serialize_pipeline_yaml(&file) {
            Ok(yaml) => yaml,
            Err(error) => return Written::Refused(error),
        };
        let builtin = pipeline_id.starts_with("builtin:");
        let target = if builtin {
            copy_id_for_builtin(pipeline_id)
        } else {
            pipeline_id.to_owned()
        };
        if !allow_reformat && let Some(original) = self.hand_formatted_definition(&target, cx) {
            self.pipelines_v4.would_reformat = Some(WouldReformatPrompt {
                pipeline_id: pipeline_id.to_owned(),
                original_yaml: original,
                reformatted_yaml: yaml,
                reason: "This file has comments or an order of its own. Saving writes it again in the standard form.".into(),
                pending,
            });
            cx.notify();
            return Written::Asked;
        }
        let persistence = core.persistence();
        let expected_sha256 = self
            .pipelines_v4
            .tile(pipeline_id)
            .map(|tile| tile.content_sha256.clone())
            .filter(|sha256| !builtin && !sha256.is_empty());
        let definition = match persistence.save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: project_id.clone(),
            pipeline_id: target.clone(),
            yaml,
            expected_sha256,
        }) {
            Ok(SavePipelineDefinitionOutcome::Saved { definition }) => definition,
            Ok(SavePipelineDefinitionOutcome::Invalid { problems }) => {
                let why = problems.first().map_or_else(
                    || "The pipeline did not pass the checks of its format.".to_owned(),
                    |problem| match problem.line {
                        Some(line) => format!("Line {line}: {}", problem.message),
                        None => problem.message.clone(),
                    },
                );
                self.pipelines_v4.yaml_problems = Some((pipeline_id.to_owned(), problems));
                return Written::Refused(why);
            }
            Ok(SavePipelineDefinitionOutcome::Conflict { .. }) => {
                self.refresh_pipelines_v4(cx);
                return Written::Refused(
                    "The file changed on disk while you were editing. It was read again: review and save once more."
                        .into(),
                );
            }
            Err(error) => return Written::Refused(format!("Could not save the file: {error}")),
        };
        if builtin {
            let _ = persistence.set_default_pipeline_enabled(&project_id, pipeline_id, false);
            self.rename_open_pipeline(pipeline_id, &target);
            self.persist_pipelines_local_layout(cx);
        }
        self.pipelines_v4.unsaved_files.remove(pipeline_id);
        self.pipelines_v4.yaml_problems = None;
        if let Some(tile) = self.pipelines_v4.tile_mut(&target) {
            tile.storage = DefinitionStorage::Repository;
            tile.is_default_copy |= builtin;
            tile.content_sha256 = definition.content_sha256.unwrap_or_default();
            tile.file = definition.file;
            tile.problems.clear();
        }
        cx.notify();
        Written::Saved(target)
    }

    /// The text of a definition that saving would change beyond its content.
    fn hand_formatted_definition(&self, pipeline_id: &str, cx: &gpui::App) -> Option<String> {
        let root = self.workspace.read(cx).root_path.clone()?;
        let path = std::path::Path::new(root.as_ref()).join(definition_relative_path(pipeline_id));
        let text = std::fs::read_to_string(path).ok()?;
        let standard = parse_pipeline_file(text.as_bytes())
            .ok()
            .and_then(|parsed| serialize_pipeline_yaml(&parsed.file).ok());
        (standard.as_deref() != Some(text.as_str())).then_some(text)
    }

    /// Everything on screen that names a pipeline follows it to its new id.
    fn rename_open_pipeline(&mut self, from: &str, to: &str) {
        let state = &mut self.pipelines_v4;
        if let Some(tile) = state.tile_mut(from) {
            tile.id = to.to_owned();
        }
        for tab in state.open_pipeline_tabs.iter_mut().filter(|id| *id == from) {
            *tab = to.to_owned();
        }
        if let PipelinesZoom::InsidePipeline { pipeline_id, .. } = &mut state.zoom
            && pipeline_id == from
        {
            *pipeline_id = to.to_owned();
        }
        if let Some((pipeline_id, _)) = &mut state.selected_node
            && pipeline_id == from
        {
            *pipeline_id = to.to_owned();
        }
        if let Some(editor) = &mut state.instructions_editor
            && editor.pipeline_id == from
        {
            editor.pipeline_id = to.to_owned();
        }
        if let Some(run) = state.shown_runs.remove(from) {
            state.shown_runs.insert(to.to_owned(), run);
        }
        state.draft_instructions = std::mem::take(&mut state.draft_instructions)
            .into_iter()
            .map(|((pipeline, agent), text)| {
                let pipeline = if pipeline == from {
                    to.to_owned()
                } else {
                    pipeline
                };
                ((pipeline, agent), text)
            })
            .collect();
        if let Some(cell) = state.layout.tile_cells.remove(from) {
            state.layout.tile_cells.insert(to.to_owned(), cell);
        }
        if let Some(places) = state.layout.node_positions.remove(from) {
            state.layout.node_positions.insert(to.to_owned(), places);
        }
        self.work_panel
            .rename_agent_tabs(&format!("v4:{from}:"), &format!("v4:{to}:"));
    }

    /// Writes the standard form the developer just accepted (`F28-Q56`, `H7`).
    pub(crate) fn confirm_would_reformat_v4(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.pipelines_v4.would_reformat.take() else {
            return;
        };
        let refused = match prompt.pending {
            PendingReformat::Generic {
                generic_id,
                agent_id,
            } => {
                let _ = self.add_generic_to_v4_pipeline(
                    &prompt.pipeline_id,
                    &generic_id,
                    &agent_id,
                    true,
                    cx,
                );
                None
            }
            PendingReformat::File(file) => {
                let pending = PendingReformat::File(file.clone());
                match self.write_definition(&prompt.pipeline_id, *file, pending, true, cx) {
                    Written::Refused(why) => Some(why),
                    Written::Saved(_) | Written::Asked => None,
                }
            }
            PendingReformat::Instructions
                if self
                    .pipelines_v4
                    .instructions_editor
                    .as_ref()
                    .is_some_and(|editor| editor.pipeline_id == prompt.pipeline_id) =>
            {
                let _ = self.save_v4_agent_instructions(true, cx);
                None
            }
            PendingReformat::Instructions => {
                Some("The agent was closed in the meantime. Open it and save again.".to_owned())
            }
        };
        if let Some(why) = refused {
            self.pipelines_v4.banner_notice = Some((why, true));
        }
        cx.notify();
    }

    /// Leaves the file exactly as the developer wrote it (`F28-Q56`).
    pub(crate) fn cancel_would_reformat_v4(&mut self, cx: &mut Context<Self>) {
        self.pipelines_v4.would_reformat = None;
        self.pipelines_v4.banner_notice = Some((
            "Nothing was written. The file is as you left it.".into(),
            false,
        ));
        cx.notify();
    }

    /// Restoring removes a file of the project, so it asks first (`UF7`).
    pub(crate) fn ask_to_restore_default(&mut self, pipeline_id: &str, cx: &mut Context<Self>) {
        if self.refuse_on_other_branch(cx) {
            return;
        }
        let Some(title) = self
            .pipelines_v4
            .tile(pipeline_id)
            .map(|tile| tile.title.clone())
        else {
            return;
        };
        self.pipelines_v4.resource_confirm = Some(ResourceActionConfirm {
            owner_id: pipeline_id.to_owned(),
            label: title,
            execution_id: None,
            process_identity: None,
            subsystem: None,
            action: ResourceConfirmKind::RestoreDefault,
        });
        if self.active_view() != crate::app_model::AppView::Agents {
            self.select_view(crate::app_model::AppView::Agents, cx);
        }
        cx.notify();
    }

    /// Goes back from the project's copy of a default to the default itself (`4B` §4.1, `H5`).
    pub(crate) fn restore_default_pipeline_v4(
        &mut self,
        pipeline_id: &str,
        cx: &mut Context<Self>,
    ) {
        let mut restored = pipeline_id.to_owned();
        let mut file = None;
        if let (Some(core), Some(project_id)) = (self.pipelines_core(), self.open_project_id(cx)) {
            let persistence = core.persistence();
            let sha256 = self
                .pipelines_v4
                .tile(pipeline_id)
                .map(|tile| tile.content_sha256.clone())
                .unwrap_or_default();
            let refused = if sha256.is_empty() {
                None
            } else {
                match persistence.remove_pipeline_definition(&project_id, pipeline_id, &sha256) {
                    Ok(DefinitionChangeOutcome::Applied) => None,
                    Ok(DefinitionChangeOutcome::Conflict { .. }) => Some(
                        "Your copy changed on disk and was read again. Look at it before you remove it."
                            .to_owned(),
                    ),
                    Ok(DefinitionChangeOutcome::Refused { reason }) => Some(reason),
                    Err(error) => Some(format!("Could not remove your copy: {error}")),
                }
            };
            if let Some(why) = refused {
                self.pipelines_v4.banner_notice = Some((why, true));
                self.refresh_pipelines_v4(cx);
                cx.notify();
                return;
            }
            let builtin =
                builtin_id_for_copy(pipeline_id).unwrap_or_else(|| pipeline_id.to_owned());
            if builtin.starts_with("builtin:") {
                let _ = persistence.set_default_pipeline_enabled(&project_id, &builtin, true);
            }
            file = persistence
                .default_pipelines(&project_id)
                .unwrap_or_default()
                .into_iter()
                .find(|default| default.pipeline_id == builtin)
                .map(|default| default.file);
            if file.is_some() && builtin != pipeline_id {
                self.rename_open_pipeline(pipeline_id, &builtin);
                self.persist_pipelines_local_layout(cx);
                restored = builtin;
            }
        } else {
            #[cfg(any(test, feature = "visual-qa"))]
            if self.pipelines_v4.demo {
                file = super::demo::tiles()
                    .into_iter()
                    .find(|tile| tile.id == pipeline_id)
                    .and_then(|tile| tile.file);
            }
        }
        self.pipelines_v4.unsaved_files.remove(pipeline_id);
        let mut title = restored.clone();
        if let (Some(file), Some(tile)) = (file.clone(), self.pipelines_v4.tile_mut(&restored)) {
            tile.is_default_copy = false;
            tile.storage = DefinitionStorage::App;
            tile.content_sha256.clear();
            tile.problems.clear();
            tile.title.clone_from(&file.name);
            tile.file = Some(file);
            title.clone_from(&tile.title);
        }
        if let Some(editor) = self.pipelines_v4.instructions_editor.as_mut()
            && editor.pipeline_id == restored
            && let Some(text) = file.iter().flat_map(|file| &file.agents).find_map(|agent| {
                (agent.id.as_str() == editor.agent_id).then(|| agent.instructions.clone())
            })
        {
            editor.original_text.clone_from(&text);
            editor.last_observed_text.clone_from(&text);
            editor.cached_size_check = None;
            editor
                .input
                .update(cx, |input, cx| input.set_value(text, cx));
            editor.feedback = Some(("The default is back.".into(), false));
        }
        self.pipelines_v4.banner_notice =
            Some((format!("{title} is the default of the app again."), false));
        self.refresh_pipelines_v4(cx);
        cx.notify();
    }

    /// Saves the selected snippet (or full instructions if nothing is selected) into the personal
    /// Skills Chest (`Subcamada-4B` §4.1, stored strictly locally in `runtime_settings`).
    pub(crate) fn save_skill_from_instructions_v4(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some((name, body)) = self.pipelines_v4.instructions_editor.as_ref().map(|ed| {
            let input = ed.input.read(cx);
            let snippet = input.selected_snippet();
            let body = if snippet.trim().is_empty() {
                input.value().to_string()
            } else {
                snippet
            };
            (ed.skill_name_input.read(cx).value().to_string(), body)
        }) else {
            return Err("No open instructions editor.".into());
        };

        let result = self.pipelines_v4.skills_chest.save_skill(name, body);
        match result {
            Ok(saved) => {
                self.persist_skills_chest();
                if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                    ed.save_skill_open = false;
                    ed.skill_name_input.update(cx, |inp, cx| inp.clear(cx));
                    ed.feedback = Some((
                        format!(
                            "Saved \"{}\" to your personal Skills Chest (local only).",
                            saved.name
                        ),
                        false,
                    ));
                }
                cx.notify();
                Ok(())
            }
            Err(err) => {
                if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                    ed.feedback = Some((err.clone(), true));
                }
                cx.notify();
                Err(err)
            }
        }
    }

    /// Inserts a personal skill at the caret or replaces the active selection in `Instructions`
    /// as an independent plain-text copy with full undo support (`Subcamada-4B` §4.1).
    pub(crate) fn insert_skill_into_instructions_v4(
        &mut self,
        skill_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(body) = self
            .pipelines_v4
            .skills_chest
            .skills
            .iter()
            .find(|s| s.id == skill_id)
            .map(|s| s.body.clone())
        else {
            return false;
        };
        let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() else {
            return false;
        };
        let prev = ed.input.read(cx).value().to_string();
        ed.push_undo_snapshot(prev);
        ed.input.update(cx, |input, cx| {
            input.insert_or_replace_at_selection(&body, cx);
        });
        ed.feedback = Some((
            "Inserted skill copy into Instructions. You can edit or undo freely.".into(),
            false,
        ));
        cx.notify();
        true
    }

    /// Undoes the last skill insertion or draft snapshot in `Instructions` (`4B` §4.1).
    pub(crate) fn undo_instructions_v4(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() else {
            return false;
        };
        let ok = ed.undo(cx);
        if ok {
            ed.feedback = Some(("Undid last instructions change.".into(), false));
        }
        cx.notify();
        ok
    }

    /// Cancels unsaved edits in `Instructions`, restoring the saved text and releasing any live lock (`4B` §4.1, `H3`).
    pub(crate) fn cancel_instructions_v4(&mut self, cx: &mut Context<Self>) {
        self.cancel_active_live_node_edit();
        let pair = self
            .pipelines_v4
            .instructions_editor
            .as_ref()
            .map(|ed| (ed.pipeline_id.clone(), ed.agent_id.clone()));
        if let Some(pair) = pair {
            self.pipelines_v4.draft_instructions.remove(&pair);
        }
        if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
            ed.cancel(cx);
        }
        cx.notify();
    }

    /// Renames a skill in the personal chest (never mutates previously inserted instructions).
    pub(crate) fn rename_skill_v4(
        &mut self,
        id: &str,
        new_name: String,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.pipelines_v4.skills_chest.rename_skill(id, new_name) {
            self.persist_skills_chest();
            cx.notify();
            true
        } else {
            false
        }
    }

    /// Edits a skill body in the personal chest (never mutates previously inserted instructions).
    pub(crate) fn edit_skill_body_v4(
        &mut self,
        id: &str,
        new_body: String,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.pipelines_v4.skills_chest.edit_skill_body(id, new_body) {
            self.persist_skills_chest();
            cx.notify();
            true
        } else {
            false
        }
    }

    /// Deletes a skill from the personal chest (never mutates previously inserted instructions).
    pub(crate) fn delete_skill_v4(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if self.pipelines_v4.skills_chest.delete_skill(id) {
            self.persist_skills_chest();
            cx.notify();
            true
        } else {
            false
        }
    }

    /// Adds a generic agent from the palette into a pipeline, handling `WouldReformat` (`F28-Q56`).
    pub(crate) fn add_generic_to_v4_pipeline(
        &mut self,
        pipeline_id: &str,
        generic_id: &str,
        agent_id: &str,
        allow_reformat: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let (Some(core), Some(project_id)) = (self.pipelines_core(), self.open_project_id(cx))
        else {
            return false;
        };
        let expected_sha256 = self
            .pipelines_v4
            .tile(pipeline_id)
            .map(|t| t.content_sha256.clone())
            .filter(|s| !s.is_empty());
        let outcome = core
            .persistence()
            .add_generic_agent_to_pipeline(AddGenericRequest {
                project_id,
                pipeline_id: pipeline_id.to_string(),
                generic_id: generic_id.to_string(),
                agent_id: agent_id.to_string(),
                expected_sha256,
                allow_reformat,
            });
        match outcome {
            Ok(AddGenericOutcome::WouldReformat { yaml }) => {
                let original = self
                    .workspace
                    .read(cx)
                    .root_path
                    .as_ref()
                    .and_then(|root| {
                        let rel = ikore_core::pipeline_files::registry::definition_relative_path(
                            pipeline_id,
                        );
                        std::fs::read_to_string(std::path::Path::new(root.as_ref()).join(rel)).ok()
                    })
                    .unwrap_or_default();
                self.pipelines_v4.would_reformat = Some(WouldReformatPrompt {
                    pipeline_id: pipeline_id.to_string(),
                    original_yaml: original,
                    reformatted_yaml: yaml,
                    reason: "This file has comments or an order of its own. Adding the agent writes it again in the standard form.".into(),
                    pending: PendingReformat::Generic {
                        generic_id: generic_id.to_string(),
                        agent_id: agent_id.to_string(),
                    },
                });
                cx.notify();
                false
            }
            Ok(AddGenericOutcome::Added { definition, .. }) => {
                self.pipelines_v4.would_reformat = None;
                if let Some(tile) = self.pipelines_v4.tile_mut(pipeline_id) {
                    tile.file = definition.file;
                    tile.content_sha256 = definition.content_sha256.unwrap_or_default();
                }
                self.pipelines_v4.banner_notice = Some((
                    format!("{} was added.", super::blocks::readable_id(agent_id)),
                    false,
                ));
                cx.notify();
                true
            }
            Ok(AddGenericOutcome::Invalid { problems }) => {
                self.pipelines_v4.yaml_problems = Some((pipeline_id.to_owned(), problems));
                cx.notify();
                false
            }
            Ok(AddGenericOutcome::Conflict { .. }) => {
                self.pipelines_v4.banner_notice = Some((
                    "The file changed on disk and was read again. Add the agent once more.".into(),
                    true,
                ));
                self.refresh_pipelines_v4(cx);
                cx.notify();
                false
            }
            Err(err) => {
                self.pipelines_v4.banner_notice =
                    Some((format!("Could not add the agent: {err}"), true));
                cx.notify();
                false
            }
        }
    }

    /// Loads every pipeline referencing `generic_id` before propagating a generic update (`N68`).
    pub(crate) fn preview_generic_agent_uses(
        &mut self,
        generic_id: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(core) = self.pipelines_core()
            && let Ok(uses) = core.persistence().generic_agent_uses(&generic_id)
        {
            self.pipelines_v4.generic_preview = Some((generic_id, uses));
            cx.notify();
        }
    }

    /// Opens the files of the paused stage for the developer to edit (`F28-Q58`).
    pub(crate) fn open_staged_edit_approve_v4(&mut self, cx: &mut Context<Self>) {
        let Some(candidate) = self.pipelines_v4.editable_candidate().cloned() else {
            self.pipelines_v4.banner_notice = Some((
                "No paused stage waits for you in this project.".into(),
                false,
            ));
            cx.notify();
            return;
        };
        if let Some(draft) = self
            .pipelines_v4
            .staged_drafts
            .remove(&candidate.checkpoint_id)
            .filter(|draft| {
                draft.candidate.expected_state_version == candidate.expected_state_version
            })
        {
            self.pipelines_v4.staged_edit_approve = Some(draft);
            cx.notify();
            return;
        }
        let files = match self.pipelines_core() {
            Some(core) => core
                .persistence()
                .list_staged_candidate_files(&candidate.execution_id),
            None => Ok(self.pipelines_v4.demo_candidate.clone()),
        };
        let files = match files {
            Ok(files) if !files.is_empty() => files,
            Ok(_) => {
                self.pipelines_v4.banner_notice = Some((
                    "The files of this version are gone. Ask for one more round instead.".into(),
                    true,
                ));
                cx.notify();
                return;
            }
            Err(error) => {
                self.pipelines_v4.banner_notice =
                    Some((format!("Could not read the files: {error}"), true));
                cx.notify();
                return;
            }
        };
        let first = files[0].clone();
        let editor = cx.new(|cx| {
            let mut input = NativeTextInput::new("", cx)
                .enter_inserts_newline()
                .compact()
                .fills();
            input.set_value(first.content.clone(), cx);
            input
        });
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        self.pipelines_v4.staged_edit_approve = Some(StagedEditApproveState {
            candidate,
            original_contents: files
                .iter()
                .map(|file| (file.relative_path.clone(), file.content.clone()))
                .collect(),
            selected_path: Some(first.relative_path),
            files,
            editor,
            error: None,
            sending: false,
        });
        cx.notify();
    }

    /// Closes the editor of a paused stage. What the developer changed waits for the next time.
    pub(crate) fn close_staged_edit_v4(&mut self, cx: &mut Context<Self>) {
        let Some(mut staged) = self.pipelines_v4.staged_edit_approve.take() else {
            return;
        };
        staged.keep_text(cx);
        staged.error = None;
        if staged.edits().next().is_some() && !staged.sending {
            self.pipelines_v4
                .staged_drafts
                .insert(staged.candidate.checkpoint_id.clone(), staged);
            self.pipelines_v4.banner_notice = Some((
                "Your edits are kept. Open Edit and approve to go on.".into(),
                false,
            ));
        }
        cx.notify();
    }

    /// Shows another file of the paused stage, keeping what was typed in this one.
    pub(crate) fn select_staged_file_v4(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(staged) = self.pipelines_v4.staged_edit_approve.as_mut() else {
            return;
        };
        staged.keep_text(cx);
        let content = staged
            .files
            .iter()
            .find(|file| file.relative_path == path)
            .map(|file| file.content.clone())
            .unwrap_or_default();
        staged.selected_path = Some(path);
        staged
            .editor
            .update(cx, |input, cx| input.set_value(content, cx));
        cx.notify();
    }

    /// Hands the edited files to the host, which checks them again without calling a model and
    /// goes on with the pipeline when they pass (`F28-Q58`). Files nobody touched stay the
    /// agent's (`H2.5`).
    pub(crate) fn submit_staged_edit_approve_v4(&mut self, cx: &mut Context<Self>) -> bool {
        let core = self.pipelines_core();
        let Some(staged) = self
            .pipelines_v4
            .staged_edit_approve
            .as_mut()
            .filter(|staged| !staged.sending)
        else {
            return false;
        };
        staged.keep_text(cx);
        let edits: Vec<StagedFileEdit> = staged
            .edits()
            .map(|file| StagedFileEdit {
                relative_path: file.relative_path.clone(),
                content: file.content.clone(),
            })
            .collect();
        if edits.is_empty() {
            staged.error = Some("Change a file before you approve it.".into());
            cx.notify();
            return false;
        }
        let Some(core) = core else {
            self.finish_staged_edit(Ok(()), cx);
            return true;
        };
        staged.sending = true;
        staged.error = None;
        let checkpoint_id = staged.candidate.checkpoint_id.clone();
        let request = EditAndApproveStagedCandidateRequest {
            checkpoint_id: checkpoint_id.clone(),
            expected_state_version: staged.candidate.expected_state_version,
            edits,
        };
        let runtime = core.runtime_handle().clone();
        cx.spawn(async move |this, cx| {
            let sent = runtime
                .spawn_blocking(move || {
                    core.persistence()
                        .edit_and_approve_staged_candidate(request)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                })
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            this.update(cx, |model, cx| {
                let open = model
                    .pipelines_v4
                    .staged_edit_approve
                    .as_ref()
                    .is_some_and(|staged| staged.candidate.checkpoint_id == checkpoint_id);
                if open {
                    model.finish_staged_edit(sent, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
        true
    }

    /// The answer of the host to an edit: the run goes on, or the editor says why not.
    fn finish_staged_edit(&mut self, sent: Result<(), String>, cx: &mut Context<Self>) {
        if let Err(why) = sent {
            if let Some(staged) = self.pipelines_v4.staged_edit_approve.as_mut() {
                staged.sending = false;
                staged.error = Some(why);
            }
        } else {
            self.pipelines_v4.staged_edit_approve = None;
            self.pipelines_v4.editable_candidates.clear();
            self.pipelines_v4.banner_notice = Some((
                "Your version is being checked. The pipeline goes on when it passes.".into(),
                false,
            ));
        }
        self.refresh_pipelines_v4(cx);
        cx.notify();
    }

    /// Stops the run or restarts the service the developer confirmed (`I40`, `M1`, `UF7`).
    pub(crate) fn confirm_resource_action(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.pipelines_v4.resource_confirm.take() else {
            return;
        };
        if confirm.action == ResourceConfirmKind::RestoreDefault {
            return self.restore_default_pipeline_v4(&confirm.owner_id, cx);
        }
        let label = confirm.label.clone();
        let (text, failed) = match (self.pipelines_core(), confirm.action) {
            (_, ResourceConfirmKind::RestoreDefault) => return,
            (None, ResourceConfirmKind::CancelRun) => (format!("{label} was stopped."), false),
            (None, ResourceConfirmKind::RestartOwner) => (format!("{label} restarted."), false),
            (Some(core), ResourceConfirmKind::RestartOwner) => {
                match confirm
                    .subsystem
                    .map(|subsystem| core.persistence().restart_subsystem(subsystem))
                {
                    Some(Ok(SubsystemRestartOutcome::Restarted { message, .. })) => {
                        (message, false)
                    }
                    Some(Ok(SubsystemRestartOutcome::Unsupported { message, .. })) => {
                        (message, true)
                    }
                    Some(Err(error)) => (format!("Could not restart {label}: {error}"), true),
                    None => (format!("{label} cannot be restarted by itself."), true),
                }
            }
            (Some(core), ResourceConfirmKind::CancelRun) => {
                let persistence = core.persistence();
                let run = confirm.execution_id.as_deref();
                let is_pulsation = run.is_some_and(|run| {
                    self.pulsations
                        .read(cx)
                        .pulsations
                        .iter()
                        .any(|pulsation| pulsation.id == run)
                });
                let stopped = match (confirm.process_identity.as_ref(), run) {
                    (Some(process), _) => match persistence.terminate_execution_process(process) {
                        Ok(TerminationOutcome::Cancelled { .. }) => Ok(()),
                        Ok(TerminationOutcome::Refused { message, .. }) => Err(message),
                        Err(error) => Err(error.to_string()),
                    },
                    (None, Some(run)) if is_pulsation => persistence
                        .cancel_pulsation_jobs(CancelPulsationJobsRequest {
                            pulsation_id: run.to_owned(),
                        })
                        .map(|_| ())
                        .map_err(|error| error.to_string()),
                    (None, Some(run)) => persistence
                        .stop_pipeline_execution(run)
                        .map(|_| ())
                        .map_err(|error| error.to_string()),
                    (None, None) => Err("it has no process to stop".to_owned()),
                };
                match stopped {
                    Ok(()) => (
                        format!("{label} was stopped. The files it wrote stay as they are."),
                        false,
                    ),
                    Err(error) => (format!("Could not stop {label}: {error}"), true),
                }
            }
        };
        if !failed
            && confirm.action == ResourceConfirmKind::CancelRun
            && let Some(snapshot) = self.pipelines_v4.resource_snapshot.as_mut()
        {
            snapshot
                .light
                .owners
                .retain(|owner| owner.owner_id != confirm.owner_id);
        }
        self.pipelines_v4.banner_notice = Some((text, failed));
        self.refresh_pipelines_v4(cx);
        cx.notify();
    }
}

impl StagedEditApproveState {
    /// The files the developer changed.
    pub(crate) fn edits(&self) -> impl Iterator<Item = &StagedCandidateFile> {
        self.files
            .iter()
            .filter(|file| self.original_contents.get(&file.relative_path) != Some(&file.content))
    }

    /// Moves what the editor has into the file it belongs to.
    fn keep_text(&mut self, cx: &gpui::App) {
        let text = self.editor.read(cx).value().to_string();
        if let Some(file) = self
            .files
            .iter_mut()
            .find(|file| Some(&file.relative_path) == self.selected_path.as_ref())
        {
            file.content = text;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn mk_agent(
    id: &str,
    display_name: &str,
    backend: &str,
    model: &str,
    instructions: &str,
    write_folders: &[&str],
    checkpoint: bool,
    loop_rounds: Option<u8>,
    consults: &[&str],
) -> AgentBlockV1 {
    AgentBlockV1 {
        id: AgentId::try_from(id.to_string()).expect("valid agent id"),
        display_name: Some(display_name.to_string()),
        instructions: instructions.to_string(),
        agent: StepAgent {
            transport: StepTransport::Cli,
            backend: Some(backend.to_string()),
            model: Some(model.to_string()),
            model_profile: None,
            thinking_level: "medium".to_string(),
            api_route_id: None,
        },
        permissions: AgentPermissionsV1 {
            write_files: PathScopeV1 {
                folders: write_folders.iter().map(|s| (*s).to_string()).collect(),
                extensions: Vec::new(),
            },
            consult_agents: consults
                .iter()
                .map(|c| AgentId::try_from((*c).to_string()).expect("valid consult id"))
                .collect(),
            ..Default::default()
        },
        limits: Default::default(),
        loop_config: loop_rounds.map(|r| LoopConfigV1 {
            enabled: true,
            triggers: LoopTriggersV1 {
                host_check_failed: true,
                invalid_artifact: true,
                reviewer_rejected: true,
            },
            session_mode: LoopSessionMode::SameSession,
            max_auto_rounds: r,
            protected_files: Default::default(),
            checks: Vec::new(),
        }),
        fallback: Default::default(),
        produces_summary: true,
        allow_cli_subagents: false,
        checkpoint: checkpoint.then(AgentCheckpointV1::default),
        calls: Vec::new(),
    }
}

pub(crate) fn mk_link(from: &str, to: &str, kind: LinkKind, artifact: Option<&str>) -> AgentLinkV1 {
    AgentLinkV1 {
        from: AgentId::try_from(from.to_string()).expect("valid from"),
        to: AgentId::try_from(to.to_string()).expect("valid to"),
        kind,
        artifact: artifact.map(str::to_string),
    }
}
