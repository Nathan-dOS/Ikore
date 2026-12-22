//! Sublayer 4B `Pipelines` actions, persistence bindings, offline fixtures, and Layer 3 bridges.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{AppContext as _, Context, Window};
use ikore_contracts::custom_pipeline::{StepAgent, StepTransport};
use ikore_contracts::identity::AgentId;
use ikore_contracts::loop_contract::{LoopConfigV1, LoopSessionMode, LoopTriggersV1};
use ikore_contracts::pipeline_file::{
    ActionNodeKind, ActionNodeV1, AgentBlockV1, AgentCheckpointV1, AgentLinkV1, AgentPermissionsV1,
    LinkKind, PathScopeV1, PipelineFileV1, PortTrigger,
};
use ikore_core::host::resources::{
    DetailedResourceSnapshot, LightResourceSnapshot, MemoryMetric, OwnerKind, OwnerResourceUsage,
    ProcessIdentity, ResourceBand, SubsystemKind, SubsystemRestartOutcome, SystemMemory,
    TerminationOutcome,
};
use ikore_core::persistence_service::{
    EditAndApproveStagedCandidateOutcome, EditAndApproveStagedCandidateRequest,
    StagedCandidateFile, StagedFileEdit,
};
use ikore_core::pipeline_files::execution::{ExecutionStatus, NodeStatus};
use ikore_core::pipeline_files::registry::{
    DefinitionState, DefinitionStorage, SavePipelineDefinitionOutcome,
    SavePipelineDefinitionRequest,
};
use ikore_core::pipeline_files::{
    AddGenericOutcome, AddGenericRequest, NodeEditSaved, NodeEditStart, serialize_pipeline_yaml,
};
use ikore_core::terminals::TerminalRunStatus;

use crate::app_model::AppModel;
use crate::pipelines_v4::{
    AgentInstructionsEditor, ExecutionTabItem, GridTileKind, InterPipelineArrow, NodeRuntimeView,
    PipelineTileEntry, PipelinesLocalLayout, PipelinesTab, PipelinesZoom, ResourceActionConfirm,
    ResourceConfirmKind, SkillsChestStore, StagedEditApproveState, TerminalTileEntry, TileUrgency,
    WouldReformatPrompt, build_simple_pipeline_file, check_instructions_utf8_limits,
    detect_write_scope_overlaps, evaluate_preflight,
};
use crate::text_input::NativeTextInput;
use crate::work_panel::AgentInspectorTab;

fn is_builtin_default_id(id: &str) -> bool {
    id.starts_with("builtin:")
        || matches!(id, "create-feature" | "implementation" | "bugfix" | "notes")
}

fn copy_id_for_builtin(id: &str) -> String {
    if let Some(suffix) = id.strip_prefix("builtin:") {
        format!("{suffix}-copy")
    } else {
        id.to_string()
    }
}

fn builtin_id_for_copy(id: &str) -> Option<String> {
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

fn urgency_from_node(status: NodeStatus) -> TileUrgency {
    match status {
        NodeStatus::Running => TileUrgency::Running,
        NodeStatus::Completed | NodeStatus::Reused => TileUrgency::Done,
        NodeStatus::Failed | NodeStatus::Interrupted => TileUrgency::Failed,
        NodeStatus::Waiting | NodeStatus::Cancelled => TileUrgency::Idle,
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

fn yaml_of_file(file: &PipelineFileV1) -> Result<String, String> {
    serialize_pipeline_yaml(file)
}

fn urgency_from_execution(status: ExecutionStatus) -> TileUrgency {
    match status {
        ExecutionStatus::Running | ExecutionStatus::Queued => TileUrgency::Running,
        ExecutionStatus::Paused => TileUrgency::WaitingQuota,
        ExecutionStatus::Failed | ExecutionStatus::Interrupted => TileUrgency::Failed,
        ExecutionStatus::Completed => TileUrgency::Done,
        ExecutionStatus::Cancelled => TileUrgency::Idle,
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

    /// Clears all project-scoped v4 state when switching workspaces (`H6.3`, `I39`).
    pub(crate) fn reset_pipelines_v4_for_project_switch(&mut self, cx: &mut Context<Self>) {
        self.cancel_active_live_node_edit();
        self.drop_pipelines_resource_view();
        self.pipelines_v4.zoom = PipelinesZoom::Overview;
        self.pipelines_v4.open_pipeline_tabs.clear();
        self.pipelines_v4.tiles.clear();
        self.pipelines_v4.inter_arrows.clear();
        self.pipelines_v4.layout = PipelinesLocalLayout::default();
        self.pipelines_v4.hovered_node = None;
        self.pipelines_v4.selected_node = None;
        self.pipelines_v4.dragging_tile = None;
        self.pipelines_v4.dragging_node = None;
        self.pipelines_v4.instructions_editor = None;
        self.pipelines_v4.draft_instructions.clear();
        self.pipelines_v4.generic_preview = None;
        self.pipelines_v4.yaml_problems.clear();
        self.pipelines_v4.would_reformat = None;
        self.pipelines_v4.staged_edit_approve = None;
        self.pipelines_v4.preflight_items.clear();
        self.pipelines_v4.terminal_tiles.clear();
        self.pipelines_v4.banner_notice = None;
        self.hydrate_pipelines_v4_local_state(cx);
    }

    /// Switches between `Canvas`, `Terminals`, and `Resources` tabs (`N179`, `I39`).
    pub(crate) fn select_pipelines_tab(&mut self, tab: PipelinesTab, cx: &mut Context<Self>) {
        self.pipelines_v4.active_tab = tab;
        if tab == PipelinesTab::Resources {
            self.open_pipelines_resource_view(cx);
        } else {
            self.drop_pipelines_resource_view();
        }
        cx.notify();
    }

    /// Subscribes to `ResourceView` while the `Resources` tab is visible (`I39`) and samples once.
    pub(crate) fn open_pipelines_resource_view(&mut self, cx: &mut Context<Self>) {
        if let Some(core) = self.core.as_ref() {
            if self.pipelines_v4.resource_view_guard.is_none() {
                self.pipelines_v4.resource_view_guard =
                    Some(core.persistence().open_resource_view());
            }
            if let Some(snap) = core.persistence().sample_resources_detailed() {
                self.pipelines_v4.resource_snapshot = Some((*snap).clone());
                self.pipelines_v4.cli_active_units = snap.light.active_cli_units;
                self.pipelines_v4.cli_cap = snap.light.global_cli_cap;
            }
        } else if self.pipelines_v4.resource_snapshot.is_none() {
            self.pipelines_v4.resource_snapshot = Some(offline_sample_resource_snapshot());
        }
        cx.notify();
    }

    /// Refreshes live pipeline definitions, defaults, branch read-only diffs, generic agents,
    /// and architecture drawings from Layer 3 when a backend `AppCore` is attached.
    pub(crate) fn refresh_pipelines_v4(&mut self, cx: &mut Context<Self>) {
        self.hydrate_pipelines_v4_local_state(cx);
        let Some(core) = self.core.clone() else {
            return;
        };
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };

        let persistence = core.persistence();
        let mut tiles = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();

        // Optional branch read-only diff map (`R5`) when inspecting another branch.
        let branch_defs: HashMap<String, Option<String>> =
            if let Some(branch) = self.inspected_branch.as_deref() {
                persistence
                    .branch_pipeline_definitions(&project_id, branch)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|b| (b.pipeline_id, b.content_sha256))
                    .collect()
            } else {
                HashMap::new()
            };

        let load_node_runtime = |exec_id: Option<&str>| -> HashMap<String, NodeRuntimeView> {
            let Some(eid) = exec_id else {
                return HashMap::new();
            };
            let Ok(Some(view)) = persistence.pipeline_execution(eid) else {
                return HashMap::new();
            };
            let mut map = HashMap::new();
            for node in &view.nodes {
                let summary = node
                    .error
                    .clone()
                    .or_else(|| node.warning.clone())
                    .or_else(|| node.progress.clone())
                    .or_else(|| {
                        node.output_text
                            .as_ref()
                            .and_then(|t| t.lines().next())
                            .map(|l| l.chars().take(96).collect())
                    })
                    .unwrap_or_default();
                map.insert(
                    node.agent_id.clone(),
                    NodeRuntimeView {
                        status_label: node.status.as_db().to_string(),
                        urgency: Some(urgency_from_node(node.status)),
                        summary,
                        ..Default::default()
                    },
                );
            }
            map
        };

        // 1. Repository / app definitions (user pipelines or customized default copies).
        if let Ok(defs) = persistence.scan_pipeline_definitions(&project_id) {
            for def in defs {
                let execs = persistence
                    .pipeline_executions(&project_id, &def.pipeline_id)
                    .unwrap_or_default();
                let urgency = execs
                    .first()
                    .map(|e| urgency_from_execution(e.status))
                    .unwrap_or(if def.problems.is_empty() {
                        TileUrgency::Idle
                    } else {
                        TileUrgency::Failed
                    });
                let header_badge = if !def.problems.is_empty() {
                    format!("{} YAML issue(s)", def.problems.len())
                } else if let Some(first) = execs.first() {
                    format!(
                        "{:?} · #{}",
                        first.status,
                        &first.id[..first.id.len().min(6)]
                    )
                } else {
                    "ready".into()
                };
                let title = def
                    .label
                    .clone()
                    .or(def.name.clone())
                    .unwrap_or_else(|| def.pipeline_id.clone());
                let executions = execs
                    .iter()
                    .take(5)
                    .map(|e| ExecutionTabItem {
                        execution_id: e.id.clone(),
                        label: format!("#{}", &e.id[..e.id.len().min(6)]),
                        urgency: urgency_from_execution(e.status),
                        status_text: format!("{:?}", e.status),
                    })
                    .collect();
                let is_default_copy = is_builtin_default_id(&def.pipeline_id)
                    || builtin_id_for_copy(&def.pipeline_id).is_some();
                let sha = def.content_sha256.unwrap_or_default();
                let changed_on_branch = self.inspected_branch.is_some()
                    && match branch_defs.get(&def.pipeline_id) {
                        Some(b_sha) => b_sha.as_deref() != Some(sha.as_str()),
                        None => true,
                    };
                let node_runtime = load_node_runtime(execs.first().map(|e| e.id.as_str()));
                seen_ids.insert(def.pipeline_id.clone());
                tiles.push(PipelineTileEntry {
                    id: def.pipeline_id,
                    title,
                    kind: if is_default_copy {
                        GridTileKind::DefaultPipeline
                    } else {
                        GridTileKind::UserPipeline
                    },
                    storage: def.storage,
                    state: def.state,
                    content_sha256: sha,
                    urgency,
                    header_badge,
                    changed_on_branch,
                    is_default_copy,
                    file: def.file,
                    problems: def.problems,
                    node_runtime,
                    executions,
                    drawing_preview: Vec::new(),
                });
            }
        }

        // 2. Built-in default pipelines not yet shadowed by a local copy.
        if let Ok(defaults) = persistence.default_pipelines(&project_id) {
            for def in defaults {
                let copy_id = copy_id_for_builtin(&def.pipeline_id);
                if seen_ids.contains(&def.pipeline_id) || seen_ids.contains(&copy_id) {
                    continue;
                }
                let execs = persistence
                    .pipeline_executions(&project_id, &def.pipeline_id)
                    .unwrap_or_default();
                let urgency = execs
                    .first()
                    .map(|e| urgency_from_execution(e.status))
                    .unwrap_or(TileUrgency::Idle);
                let header_badge = if !def.enabled {
                    "disabled".into()
                } else if let Some(first) = execs.first() {
                    format!("{:?}", first.status)
                } else {
                    "default".into()
                };
                let executions = execs
                    .iter()
                    .take(5)
                    .map(|e| ExecutionTabItem {
                        execution_id: e.id.clone(),
                        label: format!("#{}", &e.id[..e.id.len().min(6)]),
                        urgency: urgency_from_execution(e.status),
                        status_text: format!("{:?}", e.status),
                    })
                    .collect();
                let node_runtime = load_node_runtime(execs.first().map(|e| e.id.as_str()));
                tiles.push(PipelineTileEntry {
                    id: def.pipeline_id,
                    title: def.file.name.clone(),
                    kind: GridTileKind::DefaultPipeline,
                    storage: DefinitionStorage::App,
                    state: DefinitionState::Valid,
                    content_sha256: String::new(),
                    urgency,
                    header_badge,
                    changed_on_branch: false,
                    is_default_copy: false,
                    file: Some(def.file),
                    problems: Vec::new(),
                    node_runtime,
                    executions,
                    drawing_preview: Vec::new(),
                });
            }
        }

        // 3. Architecture drawings living on the exact same grid (`N184`).
        if self.canvas.drawings.is_empty() {
            let drawing_title = self
                .canvas
                .active
                .as_ref()
                .map(|d| d.title.clone())
                .unwrap_or_else(|| "Architecture Map".into());
            tiles.push(PipelineTileEntry {
                id: "drawing:architecture".into(),
                title: drawing_title,
                kind: GridTileKind::ArchitectureDrawing,
                storage: DefinitionStorage::Repository,
                state: DefinitionState::Valid,
                content_sha256: String::new(),
                urgency: TileUrgency::Idle,
                header_badge: "drawing".into(),
                changed_on_branch: false,
                is_default_copy: false,
                file: None,
                problems: Vec::new(),
                node_runtime: HashMap::new(),
                executions: Vec::new(),
                drawing_preview: vec![
                    (0.08, 0.30, 0.24, 0.38, false),
                    (0.40, 0.24, 0.22, 0.48, false),
                    (0.70, 0.32, 0.22, 0.34, true),
                ],
            });
        } else {
            for drawing in &self.canvas.drawings {
                tiles.push(PipelineTileEntry {
                    id: format!("drawing:{}", drawing.id),
                    title: drawing.title.clone(),
                    kind: GridTileKind::ArchitectureDrawing,
                    storage: DefinitionStorage::Repository,
                    state: DefinitionState::Valid,
                    content_sha256: String::new(),
                    urgency: TileUrgency::Idle,
                    header_badge: format!("drawing · r{}", drawing.revision),
                    changed_on_branch: false,
                    is_default_copy: false,
                    file: None,
                    problems: Vec::new(),
                    node_runtime: HashMap::new(),
                    executions: Vec::new(),
                    drawing_preview: vec![
                        (0.08, 0.30, 0.24, 0.38, false),
                        (0.40, 0.24, 0.22, 0.48, false),
                        (0.70, 0.32, 0.22, 0.34, true),
                    ],
                });
            }
        }

        // 4. Derive inter-pipeline overlay arrows (`N172`) from `PortTrigger::Pipelines` & `calls`.
        let mut arrows = Vec::new();
        for tile in &tiles {
            let Some(file) = tile.file.as_ref() else {
                continue;
            };
            if let PortTrigger::Pipelines { sources, .. } = &file.input.trigger {
                for src in sources {
                    arrows.push(InterPipelineArrow {
                        from_pipeline_id: src.clone(),
                        to_pipeline_id: tile.id.clone(),
                        label: "handoff".into(),
                        bidirectional: false,
                    });
                }
            }
            for agent in &file.agents {
                for call in &agent.calls {
                    arrows.push(InterPipelineArrow {
                        from_pipeline_id: tile.id.clone(),
                        to_pipeline_id: call.pipeline.clone(),
                        label: "call".into(),
                        bidirectional: true,
                    });
                }
            }
        }

        // 5. Generic agents catalog (`N12`, `N32`).
        if let Ok(generics) = persistence.generic_agents() {
            self.pipelines_v4.generic_agents = generics;
        }

        // 6. Live simultaneous `Terminals` tab tiles populated from real agent runs (`H6.1`).
        if let Some(snapshot) = self.agents.read(cx).snapshot.as_ref() {
            let mut live_terminals = Vec::new();
            let push_runs = |out: &mut Vec<TerminalTileEntry>,
                             runs: &[ikore_core::terminals::TerminalRun],
                             events: &[ikore_core::terminals::TerminalEvent],
                             default_label: &str,
                             pipeline_id: &str,
                             agent_id: &str| {
                for run in runs.iter().take(2) {
                    let backend_label = match (&run.backend, &run.model) {
                        (Some(b), Some(m)) => format!("{b:?} · {m}"),
                        (Some(b), None) => format!("{b:?}"),
                        _ => "cli".into(),
                    };
                    let lines: Vec<String> = events
                        .iter()
                        .filter(|e| e.run_id == run.id && !e.content.trim().is_empty())
                        .rev()
                        .take(3)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .map(|e| e.content.lines().next().unwrap_or_default().to_string())
                        .collect();
                    let exec_id = run
                        .pulsation_id
                        .clone()
                        .or_else(|| run.job_id.clone())
                        .unwrap_or_else(|| run.id.clone());
                    out.push(TerminalTileEntry {
                        run_id: run.id.clone(),
                        execution_id: exec_id.clone(),
                        execution_label: format!(
                            "{default_label} #{}",
                            &exec_id[..exec_id.len().min(6)]
                        ),
                        pipeline_id: pipeline_id.to_string(),
                        agent_id: agent_id.to_string(),
                        agent_name: default_label.to_string(),
                        backend_label,
                        urgency: urgency_from_terminal_status(run.status),
                        status_label: run.status.as_str().to_string(),
                        lines,
                    });
                }
            };
            for ag in &snapshot.agents {
                let role_name = format!("{:?}", ag.config.agent_role);
                push_runs(
                    &mut live_terminals,
                    &ag.recent_runs,
                    &ag.recent_events,
                    &role_name,
                    "implementation",
                    &role_name.to_ascii_lowercase(),
                );
            }
            for slot in &snapshot.automation_slots {
                let pid = slot.slot.id.split('/').next().unwrap_or("implementation");
                let aid = slot
                    .slot
                    .id
                    .split('/')
                    .nth(1)
                    .unwrap_or(slot.slot.label.as_str());
                push_runs(
                    &mut live_terminals,
                    &slot.recent_runs,
                    &slot.recent_events,
                    &slot.slot.label,
                    pid,
                    aid,
                );
            }
            for slot in &snapshot.free_form_slots {
                push_runs(
                    &mut live_terminals,
                    &slot.recent_runs,
                    &slot.recent_events,
                    &slot.slot.label,
                    "free-form",
                    &slot.slot.id,
                );
            }
            self.pipelines_v4.terminal_tiles = live_terminals;
        }

        // 7. Surface any pending `loop_exhausted` checkpoint for `F28-Q58`.
        if let Ok(Some((_, _, exec_id, _))) =
            persistence.pending_loop_exhausted_checkpoint(&project_id)
        {
            let target_pid = persistence
                .pipeline_execution(&exec_id)
                .ok()
                .flatten()
                .map(|v| v.pipeline_id)
                .unwrap_or_else(|| "implementation".into());
            if let Some(tile) = tiles
                .iter_mut()
                .find(|t| t.id == target_pid || t.id == "implementation")
            {
                tile.urgency = TileUrgency::NeedsYou;
                tile.header_badge = "needs you · loop exhausted".into();
            }
        }

        self.pipelines_v4.tiles = tiles;
        self.pipelines_v4.inter_arrows = arrows;
        self.recompute_v4_preflight(cx);
        cx.notify();
    }

    /// Recomputes pre-flight warnings/blockers for the currently opened pipeline (`4B` §4.3).
    pub(crate) fn recompute_v4_preflight(&mut self, cx: &gpui::App) {
        let Some(pid) = self.pipelines_v4.selected_pipeline_id().map(str::to_string) else {
            self.pipelines_v4.preflight_items.clear();
            return;
        };
        let Some(file) = self.pipelines_v4.tile(&pid).and_then(|t| t.file.clone()) else {
            self.pipelines_v4.preflight_items.clear();
            return;
        };
        let branch_readonly = self.inspected_branch.is_some();
        let now = chrono::Utc::now();
        let quota_pct = self
            .quota
            .overview
            .as_ref()
            .and_then(|ov| {
                ov.backends
                    .iter()
                    .filter_map(|q| q.tightest(now))
                    .map(|w| w.used_percent)
                    .reduce(f64::max)
            })
            .map(|pct| pct.round().clamp(0.0, 100.0) as u8);
        let _ = cx;
        self.pipelines_v4.preflight_items = evaluate_preflight(
            &file,
            &[],
            quota_pct,
            self.pipelines_v4.cli_active_units,
            self.pipelines_v4.cli_cap,
            branch_readonly,
            true,
        );
    }

    /// Opens a pipeline or architecture drawing from the overview grid (`620 ms` zoom flight, `N175`).
    pub(crate) fn open_pipeline_in_v4(
        &mut self,
        tile_id: String,
        execution_id: Option<String>,
        viewport_extent: f32,
        cx: &mut Context<Self>,
    ) {
        let kind = self
            .pipelines_v4
            .tile(&tile_id)
            .map(|t| t.kind)
            .unwrap_or(GridTileKind::UserPipeline);
        self.pipelines_v4.active_tab = PipelinesTab::Canvas;
        self.drop_pipelines_resource_view();
        if kind == GridTileKind::ArchitectureDrawing {
            self.pipelines_v4.zoom = PipelinesZoom::InsideDrawing {
                drawing_id: tile_id,
            };
            self.refresh_canvas(cx);
        } else {
            self.pipelines_v4.zoom_into_pipeline(
                tile_id.clone(),
                execution_id,
                viewport_extent,
                Instant::now(),
            );
            self.agents.update(cx, |agents, _| {
                agents.selected_pipeline = Some(tile_id);
            });
            self.recompute_v4_preflight(cx);
        }
        cx.notify();
    }

    /// Closes one open pipeline tab from the top strip (`R4`), returning to Overview if active.
    pub(crate) fn close_pipeline_tab_v4(&mut self, pipeline_id: &str, cx: &mut Context<Self>) {
        self.pipelines_v4
            .open_pipeline_tabs
            .retain(|id| id != pipeline_id);
        if self.pipelines_v4.selected_pipeline_id() == Some(pipeline_id) {
            self.cancel_active_live_node_edit();
            self.pipelines_v4
                .zoom_out_to_overview(1000.0, Instant::now());
            self.sync_viewing_execution(cx);
        }
        cx.notify();
    }

    /// Zooms back out to the overview grid (`560 ms`, `N175`, `Esc`).
    pub(crate) fn zoom_out_pipelines_v4(&mut self, viewport_extent: f32, cx: &mut Context<Self>) {
        self.cancel_active_live_node_edit();
        self.pipelines_v4
            .zoom_out_to_overview(viewport_extent, Instant::now());
        self.sync_viewing_execution(cx);
        cx.notify();
    }

    /// Animates fit-to-screen (`380 ms`, `N175`).
    pub(crate) fn fit_pipelines_v4(&mut self, viewport_extent: f32, cx: &mut Context<Self>) {
        self.pipelines_v4
            .fit_camera(viewport_extent, Instant::now());
        cx.notify();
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

    /// Moves an agent node freely on the canvas (`N160`) and persists locally (`N182`, never repo YAML).
    pub(crate) fn move_pipeline_node_v4(
        &mut self,
        pipeline_id: &str,
        agent_id: &str,
        pos: [f32; 2],
        cx: &mut Context<Self>,
    ) {
        self.pipelines_v4.layout.set_node_pos(
            pipeline_id,
            agent_id,
            [pos[0].max(16.0), pos[1].max(24.0)],
        );
        self.persist_pipelines_local_layout(cx);
        cx.notify();
    }

    /// Creates a new repository pipeline scaffold (`M5.1`), saves to `.ikore/pipelines/<id>.yaml`
    /// when a live backend is attached, and zooms directly into its editable graph.
    pub(crate) fn create_new_v4_pipeline(&mut self, cx: &mut Context<Self>) {
        if self.inspected_branch.is_some() {
            self.pipelines_v4.banner_notice = Some((
                "Inspecting another branch read-only. Return to the active branch to create a pipeline.".into(),
                true,
            ));
            cx.notify();
            return;
        }
        let mut n = 1usize;
        while self
            .pipelines_v4
            .tiles
            .iter()
            .any(|t| t.id == format!("custom-pipeline-{n}"))
        {
            n += 1;
        }
        let new_id = format!("custom-pipeline-{n}");
        let title = format!("Custom Pipeline {n}");
        let file = build_simple_pipeline_file(
            &title,
            vec![
                mk_agent(
                    "intake",
                    "Intake",
                    "codex",
                    "gpt-5.4",
                    "Inspect the incoming request and outline the step plan.",
                    &[],
                    false,
                    None,
                    &[],
                ),
                mk_agent(
                    "worker",
                    "Worker",
                    "codex",
                    "gpt-5.4",
                    "Execute the scoped work and summarize verifiable evidence.",
                    &["src"],
                    true,
                    None,
                    &[],
                ),
            ],
            vec![mk_link("intake", "worker", LinkKind::Forward, Some("plan"))],
            Vec::new(),
            vec![AgentId::try_from("intake".to_string()).expect("valid static id")],
            Vec::new(),
        );

        let mut content_sha256 = String::new();
        let mut saved_file = Some(file.clone());
        if let (Some(core), Some(project_id)) = (
            self.core.clone(),
            self.workspace
                .read(cx)
                .project_id
                .as_ref()
                .map(ToString::to_string),
        ) && let Ok(yaml) = yaml_of_file(&file)
        {
            match core
                .persistence()
                .save_pipeline_definition(SavePipelineDefinitionRequest {
                    project_id,
                    pipeline_id: new_id.clone(),
                    yaml,
                    expected_sha256: None,
                }) {
                Ok(SavePipelineDefinitionOutcome::Saved { definition }) => {
                    content_sha256 = definition.content_sha256.unwrap_or_default();
                    saved_file = definition.file;
                }
                Ok(SavePipelineDefinitionOutcome::Invalid { problems }) => {
                    self.pipelines_v4.yaml_problems = problems;
                    cx.notify();
                    return;
                }
                Ok(SavePipelineDefinitionOutcome::Conflict { .. }) => {
                    self.pipelines_v4.banner_notice = Some((
                        "A pipeline with this ID already exists on disk.".into(),
                        true,
                    ));
                    cx.notify();
                    return;
                }
                Err(err) => {
                    self.pipelines_v4.banner_notice =
                        Some((format!("Could not create pipeline: {err}"), true));
                    cx.notify();
                    return;
                }
            }
        }

        self.pipelines_v4.tiles.push(PipelineTileEntry {
            id: new_id.clone(),
            title,
            kind: GridTileKind::UserPipeline,
            storage: DefinitionStorage::Repository,
            state: DefinitionState::Valid,
            content_sha256,
            urgency: TileUrgency::Idle,
            header_badge: "ready".into(),
            changed_on_branch: false,
            is_default_copy: false,
            file: saved_file,
            problems: Vec::new(),
            node_runtime: HashMap::new(),
            executions: Vec::new(),
            drawing_preview: Vec::new(),
        });
        self.pipelines_v4.banner_notice = Some((
            format!("Created `{new_id}` under .ikore/pipelines/{new_id}.yaml."),
            false,
        ));
        self.open_pipeline_in_v4(new_id, None, 1000.0, cx);
    }

    /// Adds a new agent block directly ahead of the rightmost existing node (`N160`, `M5.2`).
    pub(crate) fn add_agent_to_v4_pipeline(&mut self, pipeline_id: &str, cx: &mut Context<Self>) {
        if self.inspected_branch.is_some() {
            self.pipelines_v4.banner_notice = Some((
                "Inspecting another branch read-only. Return to the active branch to edit.".into(),
                true,
            ));
            cx.notify();
            return;
        }
        let existing_ids: Vec<String> = self
            .pipelines_v4
            .tile(pipeline_id)
            .and_then(|t| t.file.as_ref())
            .map(|f| f.agents.iter().map(|a| a.id.as_str().to_string()).collect())
            .unwrap_or_default();
        let mut next_num = existing_ids.len() + 1;
        while existing_ids
            .iter()
            .any(|id| id == &format!("agent-{next_num}"))
        {
            next_num += 1;
        }
        let new_id_str = format!("agent-{next_num}");
        let Ok(agent_id) = AgentId::try_from(new_id_str.clone()) else {
            return;
        };
        let spawn = self
            .pipelines_v4
            .layout
            .spawn_ahead_pos(pipeline_id, &existing_ids);
        let prev_id = existing_ids.last().cloned();
        if let Some(tile) = self.pipelines_v4.tile_mut(pipeline_id)
            && let Some(file) = tile.file.as_mut()
        {
            file.agents.push(AgentBlockV1 {
                id: agent_id.clone(),
                display_name: Some(format!("Agent {next_num}")),
                instructions:
                    "Describe this step's fixed methodology. Case reports arrive per run.".into(),
                agent: StepAgent {
                    transport: StepTransport::Cli,
                    backend: Some("codex".into()),
                    model: Some("gpt-5.4".into()),
                    model_profile: None,
                    thinking_level: "medium".into(),
                    api_route_id: None,
                },
                permissions: AgentPermissionsV1::default(),
                limits: Default::default(),
                loop_config: None,
                fallback: Default::default(),
                produces_summary: false,
                allow_cli_subagents: false,
                checkpoint: None,
                calls: Vec::new(),
            });
            if let Some(prev) = prev_id
                && let Ok(from_id) = AgentId::try_from(prev)
            {
                file.links.push(AgentLinkV1 {
                    from: from_id,
                    to: agent_id,
                    kind: LinkKind::Forward,
                    artifact: Some("handoff".into()),
                });
            }
        }
        self.pipelines_v4
            .layout
            .set_node_pos(pipeline_id, &new_id_str, spawn);
        self.persist_pipelines_local_layout(cx);
        self.open_v4_agent_inspector(pipeline_id.to_string(), new_id_str, None, cx);
        // Mark the newly added block dirty so Save immediately writes it to repository YAML.
        if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
            ed.original_text.clear();
            ed.feedback = Some((
                "New agent added. Review instructions and click Save to persist to YAML.".into(),
                false,
            ));
        }
        cx.notify();
    }

    /// Opens Level-3 agent inspector in the accumulable right work panel (`N174`, `N161`, `4B` §4.1).
    pub(crate) fn open_v4_agent_inspector(
        &mut self,
        pipeline_id: String,
        agent_id: String,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.pipelines_v4.selected_node = Some((pipeline_id.clone(), agent_id.clone()));
        let Some((label, status, model_name, instructions, summary)) =
            self.pipelines_v4.tile(&pipeline_id).and_then(|tile| {
                let file = tile.file.as_ref()?;
                let block = file.agents.iter().find(|a| a.id.as_str() == agent_id)?;
                let rt = tile.node_runtime.get(&agent_id);
                let label = block
                    .display_name
                    .clone()
                    .unwrap_or_else(|| block.id.as_str().to_string());
                let status = rt
                    .map(|r| r.status_label.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Ready".into());
                let model_name = match (&block.agent.backend, &block.agent.model) {
                    (Some(b), Some(m)) => format!("{b} · {m}"),
                    (Some(b), None) => b.clone(),
                    _ => "Project default".into(),
                };
                let summary = rt
                    .map(|r| r.summary.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        "Click Edit instructions to inspect or customize this step.".into()
                    });
                Some((
                    label,
                    status,
                    model_name,
                    block.instructions.clone(),
                    summary,
                ))
            })
        else {
            return;
        };

        let key = format!("v4:{pipeline_id}:{agent_id}");
        self.work_panel.open_agent_tab(AgentInspectorTab {
            key,
            label,
            role: agent_id.clone(),
            status,
            model: model_name,
            summary,
        });
        self.set_context_rail_collapsed(false, cx);

        // Reuse existing editor if already open for the same `(pipeline_id, agent_id)`, otherwise initialize.
        // Never auto-lock live execution via `begin_node_edit` on inspect (`H3`); preserve drafts across tabs (`M2`).
        let same_open = self
            .pipelines_v4
            .instructions_editor
            .as_ref()
            .is_some_and(|ed| ed.pipeline_id == pipeline_id && ed.agent_id == agent_id);
        if !same_open {
            if let Some(prev) = self.pipelines_v4.instructions_editor.as_ref() {
                let prev_text = prev.input.read(cx).value().to_string();
                if prev_text != prev.original_text {
                    self.pipelines_v4
                        .draft_instructions
                        .insert((prev.pipeline_id.clone(), prev.agent_id.clone()), prev_text);
                }
            }
            self.cancel_active_live_node_edit();
            let initial_draft = self
                .pipelines_v4
                .draft_instructions
                .get(&(pipeline_id.clone(), agent_id.clone()))
                .cloned()
                .unwrap_or_else(|| instructions.clone());
            let editor = AgentInstructionsEditor::new(
                pipeline_id.clone(),
                agent_id.clone(),
                instructions,
                initial_draft,
                cx,
            );
            self.pipelines_v4.instructions_editor = Some(editor);
        }
        if let Some(window) = window {
            window.refresh();
        }
        cx.notify();
    }

    /// Saves multiline `AgentBlockV1.instructions` (`Subcamada-4B` §4.1), validating UTF-8 byte limits
    /// without truncating the draft, checking write overlaps, preserving defaults, and surfacing
    /// `WouldReformat` (`F28-Q56`) before reformatting hand-written YAML.
    pub(crate) fn save_v4_agent_instructions(
        &mut self,
        allow_reformat: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.inspected_branch.is_some() {
            if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                ed.feedback = Some((
                    "Inspecting another branch read-only. Switch back to the active branch before saving.".into(),
                    true,
                ));
            }
            cx.notify();
            return false;
        }
        let Some((pipeline_id, agent_id, draft)) =
            self.pipelines_v4.instructions_editor.as_ref().map(|ed| {
                (
                    ed.pipeline_id.clone(),
                    ed.agent_id.clone(),
                    ed.input.read(cx).value().to_string(),
                )
            })
        else {
            return false;
        };
        let Some(tile_snapshot) = self.pipelines_v4.tile(&pipeline_id).cloned() else {
            return false;
        };
        let Some(mut file) = tile_snapshot.file.clone() else {
            return false;
        };

        // 1. Validate UTF-8 byte limits WITHOUT truncating draft (`4B` §4.1).
        let size_check = check_instructions_utf8_limits(&draft, Some(&file), &agent_id);
        if let Some(err) = size_check.error {
            if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                ed.feedback = Some((err, true));
            }
            cx.notify();
            return false;
        }

        // 2. Apply instructions to candidate file & verify write scope overlaps.
        let mut updated_block = None;
        for block in &mut file.agents {
            if block.id.as_str() == agent_id {
                block.instructions = draft.clone();
                updated_block = Some(block.clone());
                break;
            }
        }
        let overlaps = detect_write_scope_overlaps(&file);
        if !overlaps.is_empty() {
            if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                ed.feedback = Some((
                    format!(
                        "Save blocked by overlapping write scopes: {}",
                        overlaps[0].reason
                    ),
                    true,
                ));
            }
            cx.notify();
            return false;
        }

        let Ok(candidate_yaml) = yaml_of_file(&file) else {
            return false;
        };

        // 3. Persist to real Layer 3 repository / app storage when `AppCore` is attached.
        let mut active_pipeline_id = pipeline_id.clone();
        let mut created_builtin_copy = false;
        if let (Some(core), Some(project_id)) = (
            self.core.clone(),
            self.workspace
                .read(cx)
                .project_id
                .as_ref()
                .map(ToString::to_string),
        ) {
            let persistence = core.persistence();
            // Built-in `builtin:*` IDs cannot be saved verbatim as repo files (`H5`): derive a valid copy ID.
            let target_pipeline_id = if pipeline_id.starts_with("builtin:") {
                created_builtin_copy = true;
                copy_id_for_builtin(&pipeline_id)
            } else {
                pipeline_id.clone()
            };

            // Detect hand-formatted YAML comments/ordering (`F28-Q56`, `H7`) before rewriting.
            if !allow_reformat && let Some(root) = self.workspace.read(cx).root_path.as_ref() {
                let rel = ikore_core::pipeline_files::registry::definition_relative_path(
                    &target_pipeline_id,
                );
                let disk_path = std::path::Path::new(root.as_ref()).join(&rel);
                if let Ok(existing_text) = std::fs::read_to_string(&disk_path) {
                    let canonical_existing =
                        ikore_core::pipeline_files::parse_pipeline_file(existing_text.as_bytes())
                            .ok()
                            .and_then(|p| serialize_pipeline_yaml(&p.file).ok());
                    let would_reformat =
                        canonical_existing.as_deref() != Some(existing_text.as_str());
                    if would_reformat {
                        self.pipelines_v4.would_reformat = Some(WouldReformatPrompt {
                            pipeline_id: pipeline_id.clone(),
                            original_yaml: existing_text,
                            reformatted_yaml: candidate_yaml,
                            reason: "This pipeline file contains custom formatting, comments, or non-canonical syntax. Saving will rewrite it in canonical YAML.".into(),
                            pending_generic: None,
                        });
                        cx.notify();
                        return false;
                    }
                }
            }

            let expected_sha = if created_builtin_copy || tile_snapshot.content_sha256.is_empty() {
                None
            } else {
                Some(tile_snapshot.content_sha256.clone())
            };
            match persistence.save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: project_id.clone(),
                pipeline_id: target_pipeline_id.clone(),
                yaml: candidate_yaml,
                expected_sha256: expected_sha,
            }) {
                Ok(SavePipelineDefinitionOutcome::Saved { definition }) => {
                    if created_builtin_copy {
                        let _ = persistence.set_default_pipeline_enabled(
                            &project_id,
                            &pipeline_id,
                            false,
                        );
                        active_pipeline_id = target_pipeline_id.clone();
                        if let Some(tile) = self.pipelines_v4.tile_mut(&pipeline_id) {
                            tile.id = target_pipeline_id.clone();
                            tile.storage = DefinitionStorage::Repository;
                            tile.is_default_copy = true;
                            tile.content_sha256 = definition.content_sha256.unwrap_or_default();
                            tile.file = definition.file;
                            tile.problems.clear();
                        }
                        for tab_id in &mut self.pipelines_v4.open_pipeline_tabs {
                            if tab_id == &pipeline_id {
                                *tab_id = target_pipeline_id.clone();
                            }
                        }
                        if let PipelinesZoom::InsidePipeline {
                            pipeline_id: ref mut zpid,
                            ..
                        } = self.pipelines_v4.zoom
                            && zpid == &pipeline_id
                        {
                            *zpid = target_pipeline_id.clone();
                        }
                        if let Some((ref mut spid, _)) = self.pipelines_v4.selected_node
                            && spid == &pipeline_id
                        {
                            *spid = target_pipeline_id.clone();
                        }
                        if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                            ed.pipeline_id = target_pipeline_id.clone();
                        }
                    } else if let Some(tile) = self.pipelines_v4.tile_mut(&pipeline_id) {
                        tile.content_sha256 = definition.content_sha256.unwrap_or_default();
                        tile.file = definition.file;
                        tile.problems.clear();
                    }
                    self.pipelines_v4.yaml_problems.clear();
                    // Forward explicit live node edit (`N8`, `N9`, `H3`) and inspect `NodeEditSaved::Invalid`.
                    if let (Some(block), Some(exec_id)) = (
                        updated_block,
                        self.pipelines_v4
                            .instructions_editor
                            .as_ref()
                            .and_then(|ed| ed.live_edit_execution_id.clone()),
                    ) {
                        match persistence.save_node_edit(&exec_id, block) {
                            Ok(NodeEditSaved::Invalid { problems }) => {
                                self.pipelines_v4.yaml_problems = problems.clone();
                                let first = problems
                                    .first()
                                    .map(|p| p.message.clone())
                                    .unwrap_or_else(|| "Live node edit failed validation.".into());
                                if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                                    ed.feedback = Some((first, true));
                                }
                                cx.notify();
                                return false;
                            }
                            Ok(
                                NodeEditSaved::ThisExecution { .. }
                                | NodeEditSaved::OnlyOnRerun { .. },
                            ) => {
                                if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                                    ed.live_edit_execution_id = None;
                                    ed.live_edit_scope = None;
                                }
                            }
                            Err(err) => {
                                if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                                    ed.feedback = Some((
                                        format!(
                                            "Saved definition, but live execution edit failed: {err}"
                                        ),
                                        true,
                                    ));
                                }
                                cx.notify();
                                return false;
                            }
                        }
                    }
                }
                Ok(SavePipelineDefinitionOutcome::Invalid { problems }) => {
                    self.pipelines_v4.yaml_problems = problems.clone();
                    let first = problems
                        .first()
                        .map(|p| {
                            if let Some(line) = p.line {
                                format!("Line {line}: {}", p.message)
                            } else {
                                p.message.clone()
                            }
                        })
                        .unwrap_or_else(|| "Pipeline YAML failed strict validation.".into());
                    if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                        ed.feedback = Some((first, true));
                    }
                    cx.notify();
                    return false;
                }
                Ok(SavePipelineDefinitionOutcome::Conflict { .. }) => {
                    if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                        ed.feedback = Some((
                            "The pipeline file changed on disk while you were editing. Reload before saving.".into(),
                            true,
                        ));
                    }
                    cx.notify();
                    return false;
                }
                Err(err) => {
                    if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                        ed.feedback = Some((format!("Could not save pipeline: {err}"), true));
                    }
                    cx.notify();
                    return false;
                }
            }
        } else if let Some(tile) = self.pipelines_v4.tile_mut(&pipeline_id) {
            tile.file = Some(file);
        }

        // 4. Default copy warning & update saved baseline (`4B` §4.1).
        let mut msg = "Instructions saved to pipeline definition.".to_string();
        if let Some(tile) = self.pipelines_v4.tile_mut(&active_pipeline_id)
            && tile.kind == GridTileKind::DefaultPipeline
        {
            tile.is_default_copy = true;
            msg = "Saved to your project copy. The built-in default stays intact — use Restore anytime.".into();
        }
        self.pipelines_v4.would_reformat = None;
        self.pipelines_v4
            .draft_instructions
            .remove(&(pipeline_id, agent_id.clone()));
        self.pipelines_v4
            .draft_instructions
            .remove(&(active_pipeline_id, agent_id));
        if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
            ed.original_text = draft.clone();
            ed.last_observed_text = draft;
            ed.cached_size_check = None;
            ed.undo_stack.clear();
            ed.feedback = Some((msg, false));
        }
        cx.notify();
        true
    }

    /// Confirms a pending `WouldReformat` prompt (`F28-Q56`, `H7`).
    pub(crate) fn confirm_would_reformat_v4(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.pipelines_v4.would_reformat.take() else {
            return;
        };
        if let Some((generic_id, agent_id)) = prompt.pending_generic {
            let _ = self.add_generic_to_v4_pipeline(
                &prompt.pipeline_id,
                &generic_id,
                &agent_id,
                true,
                cx,
            );
        } else if self
            .pipelines_v4
            .instructions_editor
            .as_ref()
            .is_some_and(|ed| ed.pipeline_id == prompt.pipeline_id)
        {
            let _ = self.save_v4_agent_instructions(true, cx);
        } else {
            self.pipelines_v4.banner_notice = Some((
                "The open editor no longer matches the pending reformat target; reopen the agent and save again.".into(),
                true,
            ));
            cx.notify();
        }
    }

    /// Cancels a pending `WouldReformat` prompt without modifying the file (`F28-Q56`).
    pub(crate) fn cancel_would_reformat_v4(&mut self, cx: &mut Context<Self>) {
        self.pipelines_v4.would_reformat = None;
        self.pipelines_v4.banner_notice = Some((
            "Reformat cancelled; the original pipeline YAML was left untouched.".into(),
            false,
        ));
        cx.notify();
    }

    /// Restores a modified default pipeline copy back to the built-in default (`4B` §4.1, `H5`).
    pub(crate) fn restore_default_pipeline_v4(
        &mut self,
        pipeline_id: &str,
        cx: &mut Context<Self>,
    ) {
        let mut restored_id = pipeline_id.to_string();
        if let (Some(core), Some(project_id)) = (
            self.core.clone(),
            self.workspace
                .read(cx)
                .project_id
                .as_ref()
                .map(ToString::to_string),
        ) {
            let persistence = core.persistence();
            let sha = self
                .pipelines_v4
                .tile(pipeline_id)
                .map(|t| t.content_sha256.clone())
                .unwrap_or_default();
            if !sha.is_empty() {
                let _ = persistence.remove_pipeline_definition(&project_id, pipeline_id, &sha);
            }
            let target_builtin =
                builtin_id_for_copy(pipeline_id).unwrap_or_else(|| pipeline_id.to_string());
            if target_builtin.starts_with("builtin:") {
                let _ =
                    persistence.set_default_pipeline_enabled(&project_id, &target_builtin, true);
            }
            if let Ok(defaults) = persistence.default_pipelines(&project_id)
                && let Some(def) = defaults
                    .into_iter()
                    .find(|d| d.pipeline_id == target_builtin)
                && let Some(tile) = self.pipelines_v4.tile_mut(pipeline_id)
            {
                tile.id = target_builtin.clone();
                tile.storage = DefinitionStorage::App;
                tile.file = Some(def.file);
                tile.is_default_copy = false;
                tile.content_sha256.clear();
                restored_id = target_builtin.clone();
            }
            if restored_id != pipeline_id {
                for tab_id in &mut self.pipelines_v4.open_pipeline_tabs {
                    if tab_id == pipeline_id {
                        *tab_id = restored_id.clone();
                    }
                }
                if let PipelinesZoom::InsidePipeline {
                    pipeline_id: ref mut zpid,
                    ..
                } = self.pipelines_v4.zoom
                    && zpid == pipeline_id
                {
                    *zpid = restored_id.clone();
                }
                if let Some((ref mut spid, _)) = self.pipelines_v4.selected_node
                    && spid == pipeline_id
                {
                    *spid = restored_id.clone();
                }
                if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut()
                    && ed.pipeline_id == pipeline_id
                {
                    ed.pipeline_id = restored_id.clone();
                }
            }
        } else if let Some(tile) = self.pipelines_v4.tile_mut(pipeline_id) {
            tile.is_default_copy = false;
            if let Some(default_tile) = build_prototype_tiles()
                .into_iter()
                .find(|t| t.id == pipeline_id)
            {
                tile.file = default_tile.file;
            }
        }
        // Sync open instructions editor if it was pointing to this restored pipeline.
        if let Some(ed) = self.pipelines_v4.instructions_editor.as_ref()
            && (ed.pipeline_id == restored_id || ed.pipeline_id == pipeline_id)
        {
            let aid = ed.agent_id.clone();
            if let Some(restored_text) = self
                .pipelines_v4
                .tile(&restored_id)
                .and_then(|t| t.file.as_ref())
                .and_then(|f| f.agents.iter().find(|a| a.id.as_str() == aid))
                .map(|a| a.instructions.clone())
                && let Some(ed_mut) = self.pipelines_v4.instructions_editor.as_mut()
            {
                ed_mut.original_text = restored_text.clone();
                ed_mut.last_observed_text = restored_text.clone();
                ed_mut.cached_size_check = None;
                ed_mut
                    .input
                    .update(cx, |input, cx| input.set_value(restored_text, cx));
                ed_mut.feedback = Some(("Restored built-in default pipeline.".into(), false));
            }
        }
        self.pipelines_v4.banner_notice = Some((
            format!("Restored `{restored_id}` to built-in default."),
            false,
        ));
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
        let Some(core) = self.core.clone() else {
            return false;
        };
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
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
                    reason: "Adding this generic agent will reformat the hand-edited YAML file. Review the preview before confirming.".into(),
                    pending_generic: Some((generic_id.to_string(), agent_id.to_string())),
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
                    format!("Added generic agent `{agent_id}` to `{pipeline_id}`."),
                    false,
                ));
                cx.notify();
                true
            }
            Ok(AddGenericOutcome::Invalid { problems }) => {
                self.pipelines_v4.yaml_problems = problems;
                cx.notify();
                false
            }
            Ok(AddGenericOutcome::Conflict { .. }) => {
                self.pipelines_v4.banner_notice = Some((
                    "Pipeline file changed on disk; refresh before adding generic agent.".into(),
                    true,
                ));
                cx.notify();
                false
            }
            Err(err) => {
                self.pipelines_v4.banner_notice =
                    Some((format!("Could not add generic agent: {err}"), true));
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
        if let Some(core) = self.core.as_ref()
            && let Ok(uses) = core.persistence().generic_agent_uses(&generic_id)
        {
            self.pipelines_v4.generic_preview = Some((generic_id, uses));
            cx.notify();
        }
    }

    /// Opens the `F28-Q58` human `Edit and approve` panel for a `loop_exhausted` checkpoint.
    pub(crate) fn open_staged_edit_approve_v4(&mut self, cx: &mut Context<Self>) {
        if let Some(core) = self.core.clone() {
            let Some(project_id) = self
                .workspace
                .read(cx)
                .project_id
                .as_ref()
                .map(ToString::to_string)
            else {
                self.pipelines_v4.banner_notice = Some((
                    "Open a project before editing staged candidates.".into(),
                    true,
                ));
                cx.notify();
                return;
            };
            let persistence = core.persistence();
            match persistence.pending_loop_exhausted_checkpoint(&project_id) {
                Ok(Some((checkpoint_id, expected_state_version, execution_id, diagnostic))) => {
                    let files = persistence
                        .list_staged_candidate_files(&execution_id)
                        .unwrap_or_default();
                    let original_contents: HashMap<String, String> = files
                        .iter()
                        .map(|f| (f.relative_path.clone(), f.content.clone()))
                        .collect();
                    let first_path = files.first().map(|f| f.relative_path.clone());
                    let first_content =
                        files.first().map(|f| f.content.clone()).unwrap_or_default();
                    let editor = cx.new(move |cx| {
                        let mut input = NativeTextInput::new("Edit staged candidate file…", cx)
                            .enter_inserts_newline()
                            .max_rows(12);
                        input.set_value(first_content, cx);
                        input
                    });
                    cx.observe(&editor, |_, _, cx| cx.notify()).detach();
                    self.pipelines_v4.staged_edit_approve = Some(StagedEditApproveState {
                        checkpoint_id,
                        expected_state_version,
                        execution_id,
                        diagnostic,
                        files,
                        original_contents,
                        selected_path: first_path,
                        editor,
                        findings: Vec::new(),
                        status_note: None,
                        checking: false,
                    });
                }
                Ok(None) => {
                    self.pipelines_v4.banner_notice = Some((
                        "No pending loop-exhausted checkpoint found for this project.".into(),
                        false,
                    ));
                }
                Err(err) => {
                    self.pipelines_v4.banner_notice = Some((
                        format!("Could not load pending loop-exhausted checkpoint: {err}"),
                        true,
                    ));
                }
            }
            cx.notify();
            return;
        }

        // Offline visual QA fallback (only when `self.core` is `None`).
        let sample = StagedCandidateFile {
            relative_path: "src/auth/refresh.rs".into(),
            content: "pub fn refresh_token(exp_secs: u64) -> bool {\n    exp_secs > 30\n}\n".into(),
            sha256: "offline-staged-sha256".into(),
            author_kind: "agent".into(),
        };
        let mut original_contents = HashMap::new();
        original_contents.insert(sample.relative_path.clone(), sample.content.clone());
        let init = sample.content.clone();
        let editor = cx.new(move |cx| {
            let mut input = NativeTextInput::new("Edit staged candidate file…", cx)
                .enter_inserts_newline()
                .max_rows(12);
            input.set_value(init, cx);
            input
        });
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        self.pipelines_v4.staged_edit_approve = Some(StagedEditApproveState {
            checkpoint_id: "cp-43-loop".into(),
            expected_state_version: 3,
            execution_id: "exec-43".into(),
            diagnostic: "Implementation exhausted 3/3 automatic rounds: host check `auth_expiry_guard` failed.".into(),
            files: vec![sample],
            original_contents,
            selected_path: Some("src/auth/refresh.rs".into()),
            editor,
            findings: vec!["auth_expiry_guard: expected threshold >= 60s before refresh".into()],
            status_note: Some((
                "Editing staged candidate directly. Deterministic host checks run on submit — zero model calls.".into(),
                false,
            )),
            checking: false,
        });
        cx.notify();
    }

    /// Switches the active staged candidate file inside the `F28-Q58` editor (`H2.5`), preserving edits.
    pub(crate) fn select_staged_file_v4(&mut self, relative_path: String, cx: &mut Context<Self>) {
        let Some(state) = self.pipelines_v4.staged_edit_approve.as_mut() else {
            return;
        };
        let current_content = state.editor.read(cx).value().to_string();
        if let Some(prev_path) = state.selected_path.clone()
            && let Some(prev_file) = state
                .files
                .iter_mut()
                .find(|f| f.relative_path == prev_path)
        {
            prev_file.content = current_content;
        }
        let next_content = state
            .files
            .iter()
            .find(|f| f.relative_path == relative_path)
            .map(|f| f.content.clone())
            .unwrap_or_default();
        state.selected_path = Some(relative_path);
        state
            .editor
            .update(cx, |inp, cx| inp.set_value(next_content, cx));
        cx.notify();
    }

    /// Submits human edits on the staged candidate (`F28-Q58`): runs deterministic host checks
    /// with ZERO model calls; refuses approval if checks fail, keeping staged edits intact.
    pub(crate) fn submit_staged_edit_approve_v4(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.pipelines_v4.staged_edit_approve.as_mut() else {
            return false;
        };
        if state.checking {
            return false;
        }
        let current_content = state.editor.read(cx).value().to_string();
        if let Some(sel_path) = state.selected_path.clone()
            && let Some(file) = state.files.iter_mut().find(|f| f.relative_path == sel_path)
        {
            file.content = current_content;
        }
        // Only submit files the developer actually modified so untouched agent files keep agent provenance (`H2.5`).
        let edits: Vec<StagedFileEdit> = state
            .files
            .iter()
            .filter(|f| {
                state
                    .original_contents
                    .get(&f.relative_path)
                    .map(String::as_str)
                    != Some(f.content.as_str())
            })
            .map(|f| StagedFileEdit {
                relative_path: f.relative_path.clone(),
                content: f.content.clone(),
            })
            .collect();
        let req = EditAndApproveStagedCandidateRequest {
            checkpoint_id: state.checkpoint_id.clone(),
            expected_state_version: state.expected_state_version,
            command_id: format!("cmd-q58-{}", uuid::Uuid::new_v4().simple()),
            edits,
        };

        if let Some(core) = self.core.clone() {
            state.checking = true;
            state.status_note = Some((
                "Running deterministic host checks (0 model calls)…".into(),
                false,
            ));
            cx.notify();
            let bg = cx.background_executor().spawn(async move {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("Failed to start check runtime: {e}"))?;
                rt.block_on(core.persistence().edit_and_approve_staged_candidate(req))
                    .map_err(|e| e.to_string())
            });
            cx.spawn(async move |entity, cx| {
                let outcome = bg.await;
                let _ = entity.update(cx, |model, cx| {
                    if let Some(st) = model.pipelines_v4.staged_edit_approve.as_mut() {
                        st.checking = false;
                    }
                    match outcome {
                        Ok(EditAndApproveStagedCandidateOutcome::Approved { .. }) => {
                            model.pipelines_v4.staged_edit_approve = None;
                            model.pipelines_v4.banner_notice = Some((
                                "Host checks passed — staged edits recorded with human provenance and checkpoint approved.".into(),
                                false,
                            ));
                            model.refresh_pipelines_v4(cx);
                        }
                        Ok(EditAndApproveStagedCandidateOutcome::ChecksFailed { findings, .. }) => {
                            if let Some(st) = model.pipelines_v4.staged_edit_approve.as_mut() {
                                st.findings = findings;
                                st.status_note = Some((
                                    "Host checks still fail — approval refused, your staged edits were kept.".into(),
                                    true,
                                ));
                            }
                            cx.notify();
                        }
                        Err(err) => {
                            if let Some(st) = model.pipelines_v4.staged_edit_approve.as_mut() {
                                st.status_note = Some((format!("Edit and approve error: {err}"), true));
                            }
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
            return true;
        }

        // Offline visual QA deterministic check (`>= 60` passes).
        let text = self
            .pipelines_v4
            .staged_edit_approve
            .as_ref()
            .map(|s| s.editor.read(cx).value().to_string())
            .unwrap_or_default();
        if text.contains("60") {
            self.pipelines_v4.staged_edit_approve = None;
            if let Some(tile) = self.pipelines_v4.tile_mut("implementation") {
                tile.urgency = TileUrgency::Done;
                tile.header_badge = "approved · human edit".into();
            }
            self.pipelines_v4.banner_notice = Some((
                "Host check `auth_expiry_guard` passed — staged edits approved without calling any model.".into(),
                false,
            ));
            cx.notify();
            true
        } else {
            if let Some(st) = self.pipelines_v4.staged_edit_approve.as_mut() {
                st.findings =
                    vec!["auth_expiry_guard: expected threshold >= 60s before refresh".into()];
                st.status_note = Some((
                    "Host check failed — approval refused and your staged edits remain intact."
                        .into(),
                    true,
                ));
            }
            cx.notify();
            false
        }
    }

    /// Requests safe confirmation before cancelling a run or restarting an owner in `Resources` (`UF7`, `M1`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn request_resource_action_confirm(
        &mut self,
        owner_id: String,
        label: String,
        execution_id: Option<String>,
        process_identity: Option<ProcessIdentity>,
        subsystem: Option<SubsystemKind>,
        action: ResourceConfirmKind,
        cx: &mut Context<Self>,
    ) {
        self.pipelines_v4.resource_confirm = Some(ResourceActionConfirm {
            owner_id,
            label,
            execution_id,
            process_identity,
            subsystem,
            action,
        });
        cx.notify();
    }

    /// Executes a confirmed resource termination/cancel or subsystem restart safely (`I40`, `M1`).
    pub(crate) fn confirm_resource_action(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.pipelines_v4.resource_confirm.take() else {
            return;
        };
        match confirm.action {
            ResourceConfirmKind::RestartOwner => {
                if let (Some(core), Some(sub)) = (self.core.as_ref(), confirm.subsystem) {
                    match core.persistence().restart_subsystem(sub) {
                        Ok(SubsystemRestartOutcome::Restarted { message, .. }) => {
                            self.pipelines_v4.banner_notice = Some((message, false));
                        }
                        Ok(SubsystemRestartOutcome::Unsupported { message, .. }) => {
                            self.pipelines_v4.banner_notice = Some((message, true));
                        }
                        Err(err) => {
                            self.pipelines_v4.banner_notice = Some((
                                format!("Could not restart `{}`: {err}", confirm.label),
                                true,
                            ));
                        }
                    }
                } else {
                    self.pipelines_v4.banner_notice =
                        Some((format!("Restart requested for `{}`.", confirm.label), false));
                }
            }
            ResourceConfirmKind::CancelRun => {
                if let Some(core) = self.core.as_ref() {
                    if let Some(ident) = confirm.process_identity.as_ref() {
                        match core.persistence().terminate_execution_process(ident) {
                            Ok(TerminationOutcome::Cancelled { .. }) => {
                                if let Some(snap) = self.pipelines_v4.resource_snapshot.as_mut() {
                                    snap.light.owners.retain(|o| o.owner_id != confirm.owner_id);
                                }
                                self.pipelines_v4.banner_notice = Some((
                                    format!(
                                        "Safely stopped `{}` via its Job Object; repository files stay intact.",
                                        confirm.label
                                    ),
                                    false,
                                ));
                            }
                            Ok(TerminationOutcome::Refused { message, .. }) => {
                                self.pipelines_v4.banner_notice = Some((message, true));
                            }
                            Err(err) => {
                                self.pipelines_v4.banner_notice = Some((
                                    format!("Could not stop `{}`: {err}", confirm.label),
                                    true,
                                ));
                            }
                        }
                    } else if let Some(exec_id) = confirm.execution_id.as_deref() {
                        match core.persistence().stop_pipeline_execution(exec_id) {
                            Ok(_) => {
                                if let Some(snap) = self.pipelines_v4.resource_snapshot.as_mut() {
                                    snap.light.owners.retain(|o| o.owner_id != confirm.owner_id);
                                }
                                self.pipelines_v4.banner_notice = Some((
                                    format!(
                                        "Safely stopped `{}` via its Job Object; repository files stay intact.",
                                        confirm.label
                                    ),
                                    false,
                                ));
                            }
                            Err(err) => {
                                self.pipelines_v4.banner_notice = Some((
                                    format!("Could not stop `{}`: {err}", confirm.label),
                                    true,
                                ));
                            }
                        }
                    }
                } else {
                    if let Some(snap) = self.pipelines_v4.resource_snapshot.as_mut() {
                        snap.light.owners.retain(|o| o.owner_id != confirm.owner_id);
                    }
                    self.pipelines_v4.banner_notice = Some((
                        format!(
                            "Safely stopped `{}` via its Job Object; repository files stay intact.",
                            confirm.label
                        ),
                        false,
                    ));
                }
            }
        }
        cx.notify();
    }

    /// Seeds the rich deterministic 4B offline fixture matching `Prototipo-v4-Pipelines.html`
    /// (6 grid tiles incl. Architecture Drawing, 4 inter-pipeline arrows, 4 live terminals,
    /// per-owner resource rows, and 2 personal skills) with ZERO real model/network calls (`F28-C4-D01`).
    pub(crate) fn seed_pipelines_v4_prototype_fixture(
        &mut self,
        include_sample_skills: bool,
        cx: &mut Context<Self>,
    ) {
        let tiles = build_prototype_tiles();
        let mut layout = PipelinesLocalLayout::default();
        // Carefully balanced free-canvas positions (`N160`) with clean link corridors.
        for (id, pos) in [
            ("intake", [24.0, 96.0]),
            ("plan", [304.0, 96.0]),
            ("coder", [584.0, 96.0]),
            ("architect", [584.0, 300.0]),
            ("tests", [876.0, 24.0]),
            ("docs", [876.0, 212.0]),
            ("reviewer", [1168.0, 110.0]),
            ("commit", [1456.0, 110.0]),
        ] {
            layout.set_node_pos("implementation", id, pos);
        }
        for (id, pos) in [
            ("repro", [48.0, 112.0]),
            ("fixer", [312.0, 112.0]),
            ("verifier", [576.0, 112.0]),
        ] {
            layout.set_node_pos("bugfix", id, pos);
        }

        self.pipelines_v4.layout = layout;
        self.pipelines_v4.tiles = tiles;
        self.pipelines_v4.inter_arrows = vec![
            InterPipelineArrow {
                from_pipeline_id: "create-feature".into(),
                to_pipeline_id: "implementation".into(),
                label: "feature brief".into(),
                bidirectional: false,
            },
            InterPipelineArrow {
                from_pipeline_id: "bugfix".into(),
                to_pipeline_id: "implementation".into(),
                label: "verified repro".into(),
                bidirectional: false,
            },
            InterPipelineArrow {
                from_pipeline_id: "implementation".into(),
                to_pipeline_id: "release-audit".into(),
                label: "PR ready".into(),
                bidirectional: false,
            },
            InterPipelineArrow {
                from_pipeline_id: "implementation".into(),
                to_pipeline_id: "docs-sync".into(),
                label: "diff summary".into(),
                bidirectional: false,
            },
        ];
        self.pipelines_v4.terminal_tiles = vec![
            TerminalTileEntry {
                run_id: "run-42-fixer".into(),
                execution_id: "exec-42".into(),
                execution_label: "Pipeline zoom flight #42".into(),
                pipeline_id: "bugfix".into(),
                agent_id: "fixer".into(),
                agent_name: "Fixer".into(),
                backend_label: "codex · gpt-5.4".into(),
                urgency: TileUrgency::Running,
                status_label: "running · 2m 14s".into(),
                lines: vec![
                    "$ cargo nextest run -E 'test(camera_flight)'".into(),
                    "PASS [0.42s] ikore-ui pipelines_v4::tests::camera_flight_matches_endpoints".into(),
                    "Verifying logarithmic mid-dip easing across 620ms zoom-in…".into(),
                ],
            },
            TerminalTileEntry {
                run_id: "run-43-coder".into(),
                execution_id: "exec-43".into(),
                execution_label: "Auth token refresh #43".into(),
                pipeline_id: "implementation".into(),
                agent_id: "coder".into(),
                agent_name: "Coder".into(),
                backend_label: "claude · sonnet-4.5".into(),
                urgency: TileUrgency::NeedsYou,
                status_label: "round 3 of 3 · loop exhausted".into(),
                lines: vec![
                    "Host check `auth_expiry_guard` failed after round 3/3.".into(),
                    "Staged candidate preserved at stage_candidates/exec-43/reconstructed/.".into(),
                    "Waiting on developer: More round · Edit and approve · Stop.".into(),
                ],
            },
            TerminalTileEntry {
                run_id: "run-43-tests".into(),
                execution_id: "exec-43".into(),
                execution_label: "Auth token refresh #43".into(),
                pipeline_id: "implementation".into(),
                agent_id: "tests".into(),
                agent_name: "Test Writer".into(),
                backend_label: "codex · gpt-5.4".into(),
                urgency: TileUrgency::Running,
                status_label: "running · 1m 08s".into(),
                lines: vec![
                    "Running integration fixture assertions in tests/auth_refresh.rs…".into(),
                    "4 passed, 0 failed, waiting on staged candidate approval.".into(),
                ],
            },
            TerminalTileEntry {
                run_id: "run-41-audit".into(),
                execution_id: "exec-41".into(),
                execution_label: "YAML strict validator #41".into(),
                pipeline_id: "release-audit".into(),
                agent_id: "auditor".into(),
                agent_name: "Release Auditor".into(),
                backend_label: "gemini · 2.5-pro".into(),
                urgency: TileUrgency::Failed,
                status_label: "failed · 18m ago".into(),
                lines: vec![
                    "Error: unknown field `layout` at line 14 (coordinates belong in local preferences).".into(),
                    "Process exited cleanly with status 2.".into(),
                ],
            },
        ];
        self.pipelines_v4.cli_active_units = 3;
        self.pipelines_v4.cli_cap = 4;
        self.pipelines_v4.cli_queued = 1;
        self.pipelines_v4.resource_snapshot = Some(offline_sample_resource_snapshot());

        if include_sample_skills && self.pipelines_v4.skills_chest.skills.is_empty() {
            let _ = self.pipelines_v4.skills_chest.save_skill(
                "Strict diff checklist".into(),
                "1. Inspect modified public contracts.\n2. Confirm zero unrelated file edits.\n3. List exact failing lines if rejecting.".into(),
            );
            let _ = self.pipelines_v4.skills_chest.save_skill(
                "Minimal reproducer".into(),
                "Write a self-contained deterministic test reproducing the failure before changing production code.".into(),
            );
        }
        cx.notify();
    }
}

#[allow(clippy::too_many_arguments)]
fn mk_agent(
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

fn mk_link(from: &str, to: &str, kind: LinkKind, artifact: Option<&str>) -> AgentLinkV1 {
    AgentLinkV1 {
        from: AgentId::try_from(from.to_string()).expect("valid from"),
        to: AgentId::try_from(to.to_string()).expect("valid to"),
        kind,
        artifact: artifact.map(str::to_string),
    }
}

pub(crate) fn build_prototype_tiles() -> Vec<PipelineTileEntry> {
    // 1. Implementation (default pipeline, full N303/R146 feature coverage)
    let impl_file = build_simple_pipeline_file(
        "Implementation",
        vec![
            mk_agent(
                "intake",
                "Spec Intake",
                "codex",
                "gpt-5.4",
                "Read the incoming feature brief and verify scope constraints before planning.\nDo not edit repository files.",
                &[],
                false,
                None,
                &[],
            ),
            mk_agent(
                "plan",
                "Architect Plan",
                "claude",
                "sonnet-4.5",
                "Produce an ordered implementation plan split into non-overlapping write scopes.",
                &[],
                true,
                None,
                &[],
            ),
            mk_agent(
                "coder",
                "Coder",
                "claude",
                "sonnet-4.5",
                "Implement the approved plan strictly inside `src/`.\nPreserve public contracts and run deterministic unit tests before delivering.",
                &["src"],
                false,
                Some(3),
                &["architect"],
            ),
            mk_agent(
                "architect",
                "Domain Consultant",
                "gemini",
                "2.5-pro",
                "Answer architectural boundary questions concisely without modifying files.",
                &[],
                false,
                None,
                &[],
            ),
            mk_agent(
                "tests",
                "Test Writer",
                "codex",
                "gpt-5.4",
                "Add unit, integration, and boundary tests inside `tests/` covering every acceptance criterion.",
                &["tests"],
                false,
                None,
                &[],
            ),
            mk_agent(
                "docs",
                "Docs Sync",
                "codex",
                "gpt-5.4",
                "Update technical notes in `docs/` matching the verified implementation.",
                &["docs"],
                false,
                Some(2),
                &[],
            ),
            mk_agent(
                "reviewer",
                "Reviewer",
                "claude",
                "sonnet-4.5",
                "Audit diff correctness, boundary conditions, and test proof. Return targeted excerpts if rejecting.",
                &[],
                true,
                None,
                &[],
            ),
        ],
        vec![
            mk_link("intake", "plan", LinkKind::Forward, Some("scope_brief")),
            mk_link("plan", "coder", LinkKind::Forward, Some("approved_plan")),
            mk_link("coder", "tests", LinkKind::Forward, Some("patch_diff")),
            mk_link("coder", "docs", LinkKind::Forward, Some("patch_diff")),
            mk_link("tests", "reviewer", LinkKind::Forward, Some("test_report")),
            mk_link("docs", "reviewer", LinkKind::Forward, Some("docs_diff")),
            mk_link(
                "reviewer",
                "coder",
                LinkKind::ReviewerReturnsToAuthor,
                Some("failing_excerpt"),
            ),
            mk_link(
                "reviewer",
                "commit",
                LinkKind::Forward,
                Some("approved_patch"),
            ),
        ],
        vec![ActionNodeV1 {
            id: AgentId::try_from("commit".to_string()).expect("valid static action id"),
            action: ActionNodeKind::Commit,
            base_branch: None,
            linked_issue: None,
            timeout_minutes: None,
        }],
        vec![AgentId::try_from("intake".to_string()).expect("valid static agent id")],
        vec![AgentId::try_from("docs".to_string()).expect("valid static agent id")],
    );

    let mut impl_rt = HashMap::new();
    impl_rt.insert(
        "intake".into(),
        NodeRuntimeView {
            status_label: "done".into(),
            urgency: Some(TileUrgency::Done),
            summary: "Verified 4 acceptance criteria from brief.".into(),
            sky_searches: vec!["auth::token_refresh".into()],
            guaranteed_rules: vec!["Read-only workspace".into(), "No shell commands".into()],
            prompt_requests: vec!["Extract acceptance checklist".into()],
            ..Default::default()
        },
    );
    impl_rt.insert(
        "plan".into(),
        NodeRuntimeView {
            status_label: "approved".into(),
            urgency: Some(TileUrgency::Done),
            summary: "Human checkpoint approved (3 files scoped).".into(),
            guaranteed_rules: vec!["Human checkpoint gate".into()],
            ..Default::default()
        },
    );
    impl_rt.insert(
        "coder".into(),
        NodeRuntimeView {
            status_label: "needs you · loop exhausted".into(),
            urgency: Some(TileUrgency::NeedsYou),
            summary: "Staged candidate ready for human Edit and approve.".into(),
            prior_name: Some("Backend Implementer".into()),
            loop_round: 3,
            loop_max: 3,
            sky_searches: vec!["refresh_token".into(), "session_expiry".into()],
            guaranteed_rules: vec![
                "Write scope restricted to `src/`".into(),
                "Host check `auth_expiry_guard` enforced".into(),
                "Git commit blocked (host-owned)".into(),
            ],
            prompt_requests: vec!["Keep diff minimal and idiomatic".into()],
            ..Default::default()
        },
    );
    impl_rt.insert(
        "tests".into(),
        NodeRuntimeView {
            status_label: "running".into(),
            urgency: Some(TileUrgency::Running),
            summary: "Running 4 boundary assertions in tests/auth_refresh.rs.".into(),
            cross_project_source: Some("payments-api".into()),
            guaranteed_rules: vec!["Write scope restricted to `tests/`".into()],
            ..Default::default()
        },
    );
    impl_rt.insert(
        "reviewer".into(),
        NodeRuntimeView {
            status_label: "waiting".into(),
            urgency: Some(TileUrgency::Idle),
            summary: "Waiting on Coder & Test Writer deliverables.".into(),
            guaranteed_rules: vec!["Human checkpoint gate".into()],
            ..Default::default()
        },
    );

    // 2. Bugfix & Triage (active pulse + handoff dot)
    let bugfix_file = build_simple_pipeline_file(
        "Bugfix & Triage",
        vec![
            mk_agent(
                "repro",
                "Reproducer",
                "codex",
                "gpt-5.4",
                "Reproduce the reported failure deterministically with a focused failing test.",
                &["tests"],
                false,
                None,
                &[],
            ),
            mk_agent(
                "fixer",
                "Fixer",
                "codex",
                "gpt-5.4",
                "Fix the root cause with minimal surface changes and verify all regression checks.",
                &["src"],
                false,
                Some(2),
                &[],
            ),
            mk_agent(
                "verifier",
                "Verifier",
                "claude",
                "sonnet-4.5",
                "Validate full test suite and prepare concise verification proof.",
                &[],
                true,
                None,
                &[],
            ),
        ],
        vec![
            mk_link("repro", "fixer", LinkKind::Forward, Some("failing_test")),
            mk_link("fixer", "verifier", LinkKind::Forward, Some("fix_patch")),
        ],
        Vec::new(),
        vec![AgentId::try_from("repro".to_string()).expect("valid static agent id")],
        Vec::new(),
    );
    let mut bugfix_rt = HashMap::new();
    bugfix_rt.insert(
        "repro".into(),
        NodeRuntimeView {
            status_label: "done".into(),
            urgency: Some(TileUrgency::Done),
            summary: "Delivered failing_test artifact.".into(),
            active_handoff_to: Some("fixer".into()),
            sky_searches: vec!["CameraFlight::sample".into()],
            guaranteed_rules: vec!["Protected test paths".into()],
            ..Default::default()
        },
    );
    bugfix_rt.insert(
        "fixer".into(),
        NodeRuntimeView {
            status_label: "running".into(),
            urgency: Some(TileUrgency::Running),
            summary: "Validating logarithmic mid-dip easing at 620 ms.".into(),
            loop_round: 1,
            loop_max: 2,
            guaranteed_rules: vec!["Write scope `src/`".into()],
            ..Default::default()
        },
    );

    // 3. Create Feature
    let feature_file = build_simple_pipeline_file(
        "Create Feature",
        vec![
            mk_agent(
                "discover",
                "Discovery",
                "claude",
                "sonnet-4.5",
                "Map impacted modules via Sky and draft feature brief.",
                &[],
                false,
                None,
                &[],
            ),
            mk_agent(
                "spec",
                "Specification",
                "claude",
                "sonnet-4.5",
                "Write testable acceptance criteria and invariants.",
                &[],
                true,
                None,
                &[],
            ),
        ],
        vec![mk_link(
            "discover",
            "spec",
            LinkKind::Forward,
            Some("brief"),
        )],
        Vec::new(),
        vec![AgentId::try_from("discover".to_string()).expect("valid static agent id")],
        Vec::new(),
    );

    // 4. Release Audit (user pipeline + branch-exclusive node)
    let audit_file = build_simple_pipeline_file(
        "Release Audit",
        vec![
            mk_agent(
                "auditor",
                "Release Auditor",
                "gemini",
                "2.5-pro",
                "Verify strict YAML contracts, crate boundaries, and release smoke results.",
                &[],
                false,
                None,
                &[],
            ),
            mk_agent(
                "signoff",
                "Sign-off Gate",
                "claude",
                "sonnet-4.5",
                "Summarize release readiness and await human sign-off.",
                &[],
                true,
                None,
                &[],
            ),
        ],
        vec![mk_link(
            "auditor",
            "signoff",
            LinkKind::Forward,
            Some("audit_log"),
        )],
        Vec::new(),
        vec![AgentId::try_from("auditor".to_string()).expect("valid static agent id")],
        Vec::new(),
    );
    let mut audit_rt = HashMap::new();
    audit_rt.insert(
        "auditor".into(),
        NodeRuntimeView {
            status_label: "failed".into(),
            urgency: Some(TileUrgency::Failed),
            summary: "Strict YAML check flagged unknown field at line 14.".into(),
            branch_exclusive: true,
            ..Default::default()
        },
    );

    // 5. Docs & Changelog (waiting quota)
    let docs_file = build_simple_pipeline_file(
        "Docs & Changelog",
        vec![mk_agent(
            "scribe",
            "Release Scribe",
            "codex",
            "gpt-5.4",
            "Draft changelog entries from merged execution summaries.",
            &["docs"],
            false,
            None,
            &[],
        )],
        Vec::new(),
        Vec::new(),
        vec![AgentId::try_from("scribe".to_string()).expect("valid static agent id")],
        Vec::new(),
    );

    vec![
        PipelineTileEntry {
            id: "create-feature".into(),
            title: "Create Feature".into(),
            kind: GridTileKind::DefaultPipeline,
            storage: DefinitionStorage::App,
            state: DefinitionState::Valid,
            content_sha256: "sha-create-feature".into(),
            urgency: TileUrgency::Done,
            header_badge: "done · #38".into(),
            changed_on_branch: false,
            is_default_copy: false,
            file: Some(feature_file),
            problems: Vec::new(),
            node_runtime: HashMap::new(),
            executions: vec![ExecutionTabItem {
                execution_id: "exec-38".into(),
                label: "#38".into(),
                urgency: TileUrgency::Done,
                status_text: "Done".into(),
            }],
            drawing_preview: Vec::new(),
        },
        PipelineTileEntry {
            id: "implementation".into(),
            title: "Implementation".into(),
            kind: GridTileKind::DefaultPipeline,
            storage: DefinitionStorage::Repository,
            state: DefinitionState::Valid,
            content_sha256: "sha-implementation".into(),
            urgency: TileUrgency::NeedsYou,
            header_badge: "needs you · #43".into(),
            changed_on_branch: true,
            is_default_copy: false,
            file: Some(impl_file),
            problems: Vec::new(),
            node_runtime: impl_rt,
            executions: vec![
                ExecutionTabItem {
                    execution_id: "exec-43".into(),
                    label: "#43".into(),
                    urgency: TileUrgency::NeedsYou,
                    status_text: "Needs you".into(),
                },
                ExecutionTabItem {
                    execution_id: "exec-40".into(),
                    label: "#40".into(),
                    urgency: TileUrgency::WaitingQuota,
                    status_text: "Waiting quota".into(),
                },
                ExecutionTabItem {
                    execution_id: "exec-38".into(),
                    label: "#38".into(),
                    urgency: TileUrgency::Done,
                    status_text: "Done".into(),
                },
            ],
            drawing_preview: Vec::new(),
        },
        PipelineTileEntry {
            id: "release-audit".into(),
            title: "Release Audit".into(),
            kind: GridTileKind::UserPipeline,
            storage: DefinitionStorage::Repository,
            state: DefinitionState::Valid,
            content_sha256: "sha-release-audit".into(),
            urgency: TileUrgency::Failed,
            header_badge: "failed · #41".into(),
            changed_on_branch: true,
            is_default_copy: false,
            file: Some(audit_file),
            problems: Vec::new(),
            node_runtime: audit_rt,
            executions: vec![ExecutionTabItem {
                execution_id: "exec-41".into(),
                label: "#41".into(),
                urgency: TileUrgency::Failed,
                status_text: "Failed".into(),
            }],
            drawing_preview: Vec::new(),
        },
        PipelineTileEntry {
            id: "bugfix".into(),
            title: "Bugfix & Triage".into(),
            kind: GridTileKind::DefaultPipeline,
            storage: DefinitionStorage::App,
            state: DefinitionState::Valid,
            content_sha256: "sha-bugfix".into(),
            urgency: TileUrgency::Running,
            header_badge: "running · #42".into(),
            changed_on_branch: false,
            is_default_copy: false,
            file: Some(bugfix_file),
            problems: Vec::new(),
            node_runtime: bugfix_rt,
            executions: vec![ExecutionTabItem {
                execution_id: "exec-42".into(),
                label: "#42".into(),
                urgency: TileUrgency::Running,
                status_text: "Running".into(),
            }],
            drawing_preview: Vec::new(),
        },
        PipelineTileEntry {
            id: "docs-sync".into(),
            title: "Docs & Changelog".into(),
            kind: GridTileKind::UserPipeline,
            storage: DefinitionStorage::Repository,
            state: DefinitionState::Valid,
            content_sha256: "sha-docs-sync".into(),
            urgency: TileUrgency::WaitingQuota,
            header_badge: "quota · #40".into(),
            changed_on_branch: false,
            is_default_copy: false,
            file: Some(docs_file),
            problems: Vec::new(),
            node_runtime: HashMap::new(),
            executions: vec![ExecutionTabItem {
                execution_id: "exec-40".into(),
                label: "#40".into(),
                urgency: TileUrgency::WaitingQuota,
                status_text: "Waiting quota".into(),
            }],
            drawing_preview: Vec::new(),
        },
        PipelineTileEntry {
            id: "drawing:architecture".into(),
            title: "Architecture Map".into(),
            kind: GridTileKind::ArchitectureDrawing,
            storage: DefinitionStorage::Repository,
            state: DefinitionState::Valid,
            content_sha256: String::new(),
            urgency: TileUrgency::Idle,
            header_badge: "drawing".into(),
            changed_on_branch: false,
            is_default_copy: false,
            file: None,
            problems: Vec::new(),
            node_runtime: HashMap::new(),
            executions: Vec::new(),
            drawing_preview: vec![
                (0.08, 0.30, 0.24, 0.38, false),
                (0.40, 0.24, 0.22, 0.48, false),
                (0.70, 0.32, 0.22, 0.34, true),
            ],
        },
    ]
}

/// Deterministic offline resource snapshot reporting memory **strictly per owner** (never summed, `N119`).
pub(crate) fn offline_sample_resource_snapshot() -> DetailedResourceSnapshot {
    let mb = |n: u64| n * 1024 * 1024;
    let gb = |n: u64| n * 1024 * 1024 * 1024;
    DetailedResourceSnapshot {
        light: LightResourceSnapshot {
            sampled_at_ms: 1_766_300_000_000,
            memory_metric: MemoryMetric::WorkingSet,
            memory_metric_header: "Working Set (per owner)".into(),
            system_memory: SystemMemory {
                total_bytes: gb(32),
                available_bytes: gb(14),
            },
            ram_band: ResourceBand::Green,
            load_band: ResourceBand::Amber,
            active_cli_units: 3,
            active_cpu_units: 2,
            global_cli_cap: 4,
            cpu_knee_warning: false,
            owners: vec![
                OwnerResourceUsage {
                    owner_id: "exec-42:fixer".into(),
                    kind: OwnerKind::Execution,
                    label: "Bugfix #42 · Fixer".into(),
                    project_id: Some("proj-ikore".into()),
                    execution_id: Some("exec-42".into()),
                    agent_id: Some("fixer".into()),
                    background: false,
                    active_processes: 2,
                    cpu_percent: 18.4,
                    working_set_bytes: mb(312),
                    private_bytes: mb(248),
                    processes: Vec::new(),
                },
                OwnerResourceUsage {
                    owner_id: "exec-43:tests".into(),
                    kind: OwnerKind::Execution,
                    label: "Implementation #43 · Test Writer".into(),
                    project_id: Some("proj-ikore".into()),
                    execution_id: Some("exec-43".into()),
                    agent_id: Some("tests".into()),
                    background: false,
                    active_processes: 3,
                    cpu_percent: 24.1,
                    working_set_bytes: mb(486),
                    private_bytes: mb(390),
                    processes: Vec::new(),
                },
                OwnerResourceUsage {
                    owner_id: "exec-pay-14:worker".into(),
                    kind: OwnerKind::Execution,
                    label: "Webhook #14 · Verifier (background)".into(),
                    project_id: Some("proj-payments".into()),
                    execution_id: Some("exec-pay-14".into()),
                    agent_id: Some("verifier".into()),
                    background: true,
                    active_processes: 1,
                    cpu_percent: 6.2,
                    working_set_bytes: mb(194),
                    private_bytes: mb(142),
                    processes: Vec::new(),
                },
            ],
        },
        external_owners: vec![
            OwnerResourceUsage {
                owner_id: "owner:app".into(),
                kind: OwnerKind::App,
                label: "Ikore Desktop (UI + Host)".into(),
                project_id: None,
                execution_id: None,
                agent_id: None,
                background: false,
                active_processes: 1,
                cpu_percent: 2.3,
                working_set_bytes: mb(218),
                private_bytes: mb(164),
                processes: Vec::new(),
            },
            OwnerResourceUsage {
                owner_id: "owner:sky".into(),
                kind: OwnerKind::Sky,
                label: "Sky Semantic Indexer".into(),
                project_id: Some("proj-ikore".into()),
                execution_id: None,
                agent_id: None,
                background: true,
                active_processes: 1,
                cpu_percent: 1.1,
                working_set_bytes: mb(148),
                private_bytes: mb(112),
                processes: Vec::new(),
            },
            OwnerResourceUsage {
                owner_id: "owner:ollama".into(),
                kind: OwnerKind::Ollama,
                label: "Ollama Local Embeddings".into(),
                project_id: None,
                execution_id: None,
                agent_id: None,
                background: true,
                active_processes: 1,
                cpu_percent: 0.4,
                working_set_bytes: mb(640),
                private_bytes: mb(610),
                processes: Vec::new(),
            },
            OwnerResourceUsage {
                owner_id: "owner:mcp".into(),
                kind: OwnerKind::McpBridge,
                label: "ikore-mcp Bridge".into(),
                project_id: None,
                execution_id: None,
                agent_id: None,
                background: true,
                active_processes: 1,
                cpu_percent: 0.2,
                working_set_bytes: mb(42),
                private_bytes: mb(28),
                processes: Vec::new(),
            },
        ],
    }
}
