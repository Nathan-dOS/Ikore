use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ikore_core::AppCore;
use ikore_core::custom_pipelines::{
    CustomPipelinesSnapshot, DecidePipelineGateRequest, PipelineValidationError,
    SaveCustomPipelineOutcome, SaveCustomPipelineRequest,
};
use ikore_core::llm::{
    AgentExecutionTarget, AgentRole, FreeFormProviderRouteBinding, LlmEventEnvelope,
    LlmExecutionListItem, LlmStreamEvent, UpsertFreeFormProviderRouteBindingRequest,
};
use ikore_core::persistence_service::{
    CancelAgentApiExecutionRequest, CliFallbackCheckpoint, ListAgentApiExecutionsRequest,
    PersistenceCommandError, ResolveCliFallbackRequest, ResolveCliFallbackResponse,
    StartFreeFormApiRunRequest, StartFreeFormApiRunResponse, ValidateCliFallbackRequest,
    ValidateCliFallbackResponse,
};
use ikore_core::terminals::{
    CliBackend, CliModelCatalogSnapshot, CreateFreeFormSlotRequest, ResumeManualRunRequest,
    StartFreeFormRunRequest, StartManualRunRequest, TerminalEvent, TerminalEventEnvelope,
    TerminalRun, TerminalsSnapshot, UpdateCliAgentConfigRequest, UpdateFreeFormSlotRequest,
};

use crate::errors::UiCommandError;

pub(crate) type AgentsFuture<T> =
    Pin<Box<dyn Future<Output = Result<T, UiCommandError>> + Send + 'static>>;

#[derive(Debug)]
pub(crate) struct AgentsDashboardSnapshot {
    pub(crate) terminals: TerminalsSnapshot,
    pub(crate) fallbacks: Vec<CliFallbackCheckpoint>,
    pub(crate) free_form_bindings: Vec<FreeFormProviderRouteBinding>,
    pub(crate) api_executions: HashMap<String, Vec<LlmExecutionListItem>>,
    /// Plan-window change per recent CLI run, by run id (ADR-028 attribution).
    pub(crate) quota_deltas: HashMap<String, Vec<ikore_core::quota::RunQuotaDelta>>,
    /// What each live run did last, for a UI that opens mid-run (ADR-040 M5).
    pub(crate) live_activity: Vec<ikore_core::terminals::AgentActivitySnapshotV1>,
    /// The developer's pipelines, their boxes and recent runs (feature 25).
    pub(crate) pipelines: CustomPipelinesSnapshot,
    /// Stage verifiers attached after default pipeline stages (feature 25, M4).
    pub(crate) verifiers: ikore_core::stage_verifiers::StageVerifiersSnapshot,
}

fn unsupported<T: Send + 'static>() -> AgentsFuture<T> {
    Box::pin(async {
        Err(UiCommandError::from_chat_parts(
            "agents_error",
            "Pipelines are not available here.",
        ))
    })
}

/// What a pipeline's scope menu does (feature 25, M2b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PipelineScopeAction {
    /// `Add global pipeline…`: a box for a global pipeline here.
    Add,
    /// `Remove from this project`: the box goes, the global pipeline stays.
    Remove,
    MakeGlobal,
    /// A global pipeline only this project shows becomes the project's own.
    MoveToProject,
    /// A child becomes independent with what it resolves to now.
    Detach,
}

pub(crate) trait AgentsBackend: Send + Sync {
    /// Creates a pipeline or saves its new version (feature 25).
    fn save_pipeline(
        &self,
        _request: SaveCustomPipelineRequest,
    ) -> AgentsFuture<SaveCustomPipelineOutcome> {
        unsupported()
    }
    fn set_pipeline_archived(
        &self,
        _project_id: String,
        _pipeline_id: String,
        _archived: bool,
    ) -> AgentsFuture<SaveCustomPipelineOutcome> {
        unsupported()
    }
    fn delete_pipeline(&self, _project_id: String, _pipeline_id: String) -> AgentsFuture<()> {
        unsupported()
    }
    fn start_pipeline_run(
        &self,
        _project_id: String,
        _pipeline_id: String,
    ) -> AgentsFuture<String> {
        unsupported()
    }
    fn cancel_pipeline_run(&self, _project_id: String, _run_id: String) -> AgentsFuture<()> {
        unsupported()
    }
    fn resume_pipeline_run(&self, _project_id: String, _run_id: String) -> AgentsFuture<()> {
        unsupported()
    }
    fn decide_pipeline_gate(&self, _request: DecidePipelineGateRequest) -> AgentsFuture<()> {
        unsupported()
    }
    /// Stage verifiers behind the default stages (feature 25, M4).
    fn create_stage_verifier(
        &self,
        _project_id: String,
        _draft: ikore_core::stage_verifiers::StageVerifierDraft,
    ) -> AgentsFuture<ikore_core::stage_verifiers::SaveStageVerifierOutcome> {
        unsupported()
    }
    fn update_stage_verifier(
        &self,
        _project_id: String,
        _verifier_id: String,
        _draft: ikore_core::stage_verifiers::StageVerifierDraft,
    ) -> AgentsFuture<ikore_core::stage_verifiers::SaveStageVerifierOutcome> {
        unsupported()
    }
    fn set_stage_verifier_enabled(
        &self,
        _project_id: String,
        _verifier_id: String,
        _enabled: bool,
    ) -> AgentsFuture<ikore_core::stage_verifiers::StageVerifierView> {
        unsupported()
    }
    fn delete_stage_verifier(&self, _project_id: String, _verifier_id: String) -> AgentsFuture<()> {
        unsupported()
    }
    fn stage_verifier_runs(
        &self,
        _verifier_id: String,
    ) -> AgentsFuture<Vec<ikore_core::stage_verifiers::StageVerifierRunView>> {
        unsupported()
    }
    /// Settings › Composition: the automation lane's ceiling.
    fn set_automation_max_concurrent(&self, _value: u32) -> AgentsFuture<()> {
        unsupported()
    }
    /// Where a pipeline lives and which projects show it; refusals come back
    /// for the panel, an empty list means done.
    fn change_pipeline_scope(
        &self,
        _project_id: String,
        _pipeline_id: String,
        _action: PipelineScopeAction,
    ) -> AgentsFuture<Vec<PipelineValidationError>> {
        unsupported()
    }
    /// This project's own trigger for a global pipeline, or back to the
    /// pipeline's (`None`) (feature 25, M3, R4b).
    fn set_pipeline_trigger(
        &self,
        _project_id: String,
        _pipeline_id: String,
        _trigger: Option<ikore_core::custom_pipelines::PipelineTrigger>,
    ) -> AgentsFuture<Vec<PipelineValidationError>> {
        unsupported()
    }
    fn snapshot(&self, project_id: String) -> AgentsFuture<AgentsDashboardSnapshot>;
    fn refresh_snapshot(&self, project_id: String) -> AgentsFuture<AgentsDashboardSnapshot>;
    fn model_catalog(
        &self,
        project_id: String,
        backend: CliBackend,
        refresh: bool,
    ) -> AgentsFuture<CliModelCatalogSnapshot>;
    fn update_config(
        &self,
        request: UpdateCliAgentConfigRequest,
    ) -> AgentsFuture<ikore_core::terminals::CliAgentConfig>;
    fn start_manual(&self, request: StartManualRunRequest) -> AgentsFuture<TerminalRun>;
    fn start_free_form(&self, request: StartFreeFormRunRequest) -> AgentsFuture<TerminalRun>;
    fn start_free_form_api(
        &self,
        request: StartFreeFormApiRunRequest,
    ) -> AgentsFuture<StartFreeFormApiRunResponse>;
    fn cancel_api_execution(&self, execution_id: String) -> AgentsFuture<bool>;
    fn upsert_free_form_binding(
        &self,
        request: UpsertFreeFormProviderRouteBindingRequest,
    ) -> AgentsFuture<FreeFormProviderRouteBinding>;
    fn resume_manual(&self, request: ResumeManualRunRequest) -> AgentsFuture<TerminalRun>;
    /// What resuming a session would tell the agent (ADR-037 M3); `None`
    /// where the backend cannot say.
    fn preview_resume(
        &self,
        _project_id: String,
        _source_run_id: String,
    ) -> AgentsFuture<Option<ikore_core::terminals::ResumePreview>> {
        Box::pin(async { Ok(None) })
    }
    fn create_free_form(
        &self,
        request: CreateFreeFormSlotRequest,
    ) -> AgentsFuture<ikore_core::terminals::TerminalSlot>;
    fn update_free_form(
        &self,
        request: UpdateFreeFormSlotRequest,
    ) -> AgentsFuture<ikore_core::terminals::TerminalSlot>;
    fn delete_free_form(
        &self,
        project_id: String,
        slot_id: String,
        expected_version: u64,
    ) -> AgentsFuture<()>;
    fn reorder_free_form(&self, project_id: String, slot_ids: Vec<String>) -> AgentsFuture<()>;
    fn cancel(&self, run_id: String) -> AgentsFuture<bool>;
    /// The last `limit` events of a run: a long run is read from its end.
    fn events_tail(&self, run_id: String, limit: usize) -> AgentsFuture<Vec<TerminalEvent>>;
    /// The files a stage job published, with the lines each added and
    /// removed (PI-Desktop PD6); empty where the backend cannot say.
    fn run_changes(
        &self,
        _project_id: String,
        _job_id: String,
    ) -> AgentsFuture<Vec<crate::run_changes::RunFileChange>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    /// One published file against what it replaced (PD6).
    fn file_change(
        &self,
        _project_id: String,
        _artifact_id: String,
    ) -> AgentsFuture<Option<crate::run_changes::FileChangeDiff>> {
        Box::pin(async { Ok(None) })
    }
    fn clear_history(&self, project_id: String, role: Option<AgentRole>) -> AgentsFuture<usize>;
    fn clear_slot_history(&self, project_id: String, slot_id: String) -> AgentsFuture<usize>;
    fn export_history(&self, project_id: String, run_id: String) -> AgentsFuture<String>;
    fn export_api_execution(
        &self,
        project_id: String,
        target: AgentExecutionTarget,
        execution_id: String,
    ) -> AgentsFuture<String>;
    fn resolve_fallback(
        &self,
        request: ResolveCliFallbackRequest,
    ) -> AgentsFuture<ResolveCliFallbackResponse>;
    /// Runs the CLI contract probe behind a `cli_version_unvalidated` fallback; resumes the
    /// pulsation on success, downgrades the fallback to `cli_validation_failed` otherwise.
    fn validate_fallback(
        &self,
        request: ValidateCliFallbackRequest,
    ) -> AgentsFuture<ValidateCliFallbackResponse>;
}

pub(crate) struct CoreAgentsBackend {
    core: Arc<AppCore>,
}

impl CoreAgentsBackend {
    pub(crate) fn new(core: Arc<AppCore>) -> Self {
        Self { core }
    }
}

fn terminal_error(error: ikore_core::terminals::TerminalError) -> UiCommandError {
    UiCommandError::from_chat_parts("agents_error", error.to_string())
}

fn persistence_error(
    error: ikore_core::persistence_service::PersistenceServiceError,
) -> UiCommandError {
    UiCommandError::from(PersistenceCommandError::from(error))
}

fn complete_dashboard_snapshot(
    core: &AppCore,
    terminals: TerminalsSnapshot,
) -> Result<AgentsDashboardSnapshot, UiCommandError> {
    let persistence = core.persistence();
    let fallbacks = persistence
        .list_cli_fallbacks(&terminals.project_id)
        .map_err(persistence_error)?;
    let free_form_bindings = persistence
        .list_free_form_provider_route_bindings(&terminals.project_id)
        .map_err(persistence_error)?
        .bindings;
    let mut api_executions = HashMap::new();
    let targets = terminals
        .agents
        .iter()
        .map(|agent| AgentExecutionTarget::canonical(agent.config.agent_role))
        .chain(
            terminals
                .free_form_slots
                .iter()
                .chain(&terminals.archived_free_form_slots)
                .map(|slot| AgentExecutionTarget::free_form(slot.slot.id.clone())),
        );
    for target in targets {
        let key = target.stable_key();
        let executions = persistence
            .list_agent_api_executions(ListAgentApiExecutionsRequest {
                project_id: terminals.project_id.clone(),
                target,
                limit: Some(20),
            })
            .map_err(persistence_error)?
            .executions;
        api_executions.insert(key, executions);
    }
    let quota_deltas = core.terminals().quota_meter().run_deltas_many(
        terminals
            .agents
            .iter()
            .flat_map(|agent| &agent.recent_runs)
            .chain(
                terminals
                    .automation_slots
                    .iter()
                    .flat_map(|slot| &slot.recent_runs),
            )
            .map(|run| run.id.as_str()),
    );
    let live_activity = core.terminals().live_activity(&terminals.project_id);
    let pipelines = persistence
        .custom_pipelines_snapshot(&terminals.project_id)
        .map_err(persistence_error)?;
    let verifiers = persistence
        .stage_verifiers_snapshot(&terminals.project_id)
        .map_err(persistence_error)?;
    Ok(AgentsDashboardSnapshot {
        terminals,
        fallbacks,
        free_form_bindings,
        api_executions,
        quota_deltas,
        live_activity,
        pipelines,
        verifiers,
    })
}

/// A persistence command on the blocking pool.
fn blocking<T: Send + 'static>(
    core: &Arc<AppCore>,
    command: impl FnOnce(
        &AppCore,
    ) -> Result<T, ikore_core::persistence_service::PersistenceServiceError>
    + Send
    + 'static,
) -> AgentsFuture<T> {
    let core = Arc::clone(core);
    let runtime = core.runtime_handle().clone();
    Box::pin(async move {
        runtime
            .spawn_blocking(move || command(&core))
            .await
            .map_err(|error| {
                UiCommandError::worker(format!("pipeline worker interrupted: {error}"))
            })?
            .map_err(persistence_error)
    })
}

impl AgentsBackend for CoreAgentsBackend {
    fn save_pipeline(
        &self,
        request: SaveCustomPipelineRequest,
    ) -> AgentsFuture<SaveCustomPipelineOutcome> {
        blocking(&self.core, move |core| {
            core.persistence().save_custom_pipeline(request)
        })
    }

    fn set_pipeline_archived(
        &self,
        project_id: String,
        pipeline_id: String,
        archived: bool,
    ) -> AgentsFuture<SaveCustomPipelineOutcome> {
        blocking(&self.core, move |core| {
            core.persistence()
                .set_custom_pipeline_archived(&project_id, &pipeline_id, archived)
        })
    }

    fn delete_pipeline(&self, project_id: String, pipeline_id: String) -> AgentsFuture<()> {
        blocking(&self.core, move |core| {
            core.persistence()
                .delete_custom_pipeline(&project_id, &pipeline_id)
        })
    }

    fn start_pipeline_run(&self, project_id: String, pipeline_id: String) -> AgentsFuture<String> {
        blocking(&self.core, move |core| {
            core.persistence()
                .start_custom_pipeline_run(&project_id, &pipeline_id)
        })
    }

    fn cancel_pipeline_run(&self, project_id: String, run_id: String) -> AgentsFuture<()> {
        blocking(&self.core, move |core| {
            core.persistence()
                .cancel_custom_pipeline_run(&project_id, &run_id)
        })
    }

    fn resume_pipeline_run(&self, project_id: String, run_id: String) -> AgentsFuture<()> {
        blocking(&self.core, move |core| {
            core.persistence()
                .resume_custom_pipeline_run(&project_id, &run_id)
        })
    }

    fn create_stage_verifier(
        &self,
        project_id: String,
        draft: ikore_core::stage_verifiers::StageVerifierDraft,
    ) -> AgentsFuture<ikore_core::stage_verifiers::SaveStageVerifierOutcome> {
        blocking(&self.core, move |core| {
            core.persistence().create_stage_verifier(&project_id, draft)
        })
    }

    fn update_stage_verifier(
        &self,
        project_id: String,
        verifier_id: String,
        draft: ikore_core::stage_verifiers::StageVerifierDraft,
    ) -> AgentsFuture<ikore_core::stage_verifiers::SaveStageVerifierOutcome> {
        blocking(&self.core, move |core| {
            core.persistence()
                .update_stage_verifier(&project_id, &verifier_id, draft)
        })
    }

    fn set_stage_verifier_enabled(
        &self,
        project_id: String,
        verifier_id: String,
        enabled: bool,
    ) -> AgentsFuture<ikore_core::stage_verifiers::StageVerifierView> {
        blocking(&self.core, move |core| {
            core.persistence()
                .set_stage_verifier_enabled(&project_id, &verifier_id, enabled)
        })
    }

    fn delete_stage_verifier(&self, project_id: String, verifier_id: String) -> AgentsFuture<()> {
        blocking(&self.core, move |core| {
            core.persistence()
                .delete_stage_verifier(&project_id, &verifier_id)
        })
    }

    fn stage_verifier_runs(
        &self,
        verifier_id: String,
    ) -> AgentsFuture<Vec<ikore_core::stage_verifiers::StageVerifierRunView>> {
        blocking(&self.core, move |core| {
            core.persistence()
                .list_stage_verifier_runs_for_verifier(&verifier_id)
        })
    }

    fn decide_pipeline_gate(&self, request: DecidePipelineGateRequest) -> AgentsFuture<()> {
        blocking(&self.core, move |core| {
            core.persistence().decide_custom_pipeline_gate(request)
        })
    }

    fn set_automation_max_concurrent(&self, value: u32) -> AgentsFuture<()> {
        blocking(&self.core, move |core| {
            core.persistence().set_automation_max_concurrent(value)
        })
    }

    fn change_pipeline_scope(
        &self,
        project_id: String,
        pipeline_id: String,
        action: PipelineScopeAction,
    ) -> AgentsFuture<Vec<PipelineValidationError>> {
        blocking(&self.core, move |core| {
            let store = core.persistence();
            let (project, pipeline) = (project_id.as_str(), pipeline_id.as_str());
            let outcome = match action {
                PipelineScopeAction::Add => store.activate_custom_pipeline(project, pipeline)?,
                PipelineScopeAction::Remove => {
                    store.deactivate_custom_pipeline(project, pipeline)?;
                    return Ok(Vec::new());
                }
                PipelineScopeAction::MakeGlobal => {
                    store.make_custom_pipeline_global(project, pipeline)?
                }
                PipelineScopeAction::MoveToProject => {
                    store.move_custom_pipeline_to_project(project, pipeline)?
                }
                PipelineScopeAction::Detach => store.detach_custom_pipeline(project, pipeline)?,
            };
            Ok(match outcome {
                SaveCustomPipelineOutcome::Saved { .. } => Vec::new(),
                SaveCustomPipelineOutcome::Invalid { errors } => errors,
            })
        })
    }

    fn set_pipeline_trigger(
        &self,
        project_id: String,
        pipeline_id: String,
        trigger: Option<ikore_core::custom_pipelines::PipelineTrigger>,
    ) -> AgentsFuture<Vec<PipelineValidationError>> {
        blocking(&self.core, move |core| {
            let outcome = core.persistence().set_custom_pipeline_trigger(
                ikore_core::custom_pipelines::SetPipelineTriggerRequest {
                    project_id,
                    pipeline_id,
                    trigger,
                },
            )?;
            Ok(match outcome {
                SaveCustomPipelineOutcome::Saved { .. } => Vec::new(),
                SaveCustomPipelineOutcome::Invalid { errors } => errors,
            })
        })
    }

    fn snapshot(&self, project_id: String) -> AgentsFuture<AgentsDashboardSnapshot> {
        let terminals = self.core.terminals();
        let core = Arc::clone(&self.core);
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            let terminals = runtime
                .spawn(async move { terminals.snapshot(&project_id).await })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("task de Agents interrompida: {error}"))
                })?
                .map_err(terminal_error)?;
            complete_dashboard_snapshot(&core, terminals)
        })
    }

    fn refresh_snapshot(&self, project_id: String) -> AgentsFuture<AgentsDashboardSnapshot> {
        let terminals = self.core.terminals();
        let core = Arc::clone(&self.core);
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            let terminals = runtime
                .spawn(async move {
                    terminals.refresh_discovery().await;
                    terminals.snapshot(&project_id).await
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("task de Agents interrompida: {error}"))
                })?
                .map_err(terminal_error)?;
            complete_dashboard_snapshot(&core, terminals)
        })
    }

    fn model_catalog(
        &self,
        project_id: String,
        backend: CliBackend,
        refresh: bool,
    ) -> AgentsFuture<CliModelCatalogSnapshot> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn(async move { terminals.model_catalog(&project_id, backend, refresh).await })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("model catalog task interrupted: {error}"))
                })?
                .map_err(terminal_error)
        })
    }

    fn update_config(
        &self,
        request: UpdateCliAgentConfigRequest,
    ) -> AgentsFuture<ikore_core::terminals::CliAgentConfig> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || terminals.update_config(request))
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("worker de Agents interrompido: {error}"))
                })?
                .map_err(terminal_error)
        })
    }

    fn start_manual(&self, request: StartManualRunRequest) -> AgentsFuture<TerminalRun> {
        let persistence = self.core.persistence().clone();
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        let project_id = request.project_id.clone();
        Box::pin(async move {
            let _guard = persistence
                .admit_manual_execution(
                    &project_id,
                    &format!("manual-preflight:{project_id}"),
                    None,
                )
                .ok();
            runtime
                .spawn(async move { terminals.start_manual(request).await })
                .await
                .map_err(|error| UiCommandError::worker(error.to_string()))?
                .map_err(terminal_error)
        })
    }

    fn start_free_form(&self, request: StartFreeFormRunRequest) -> AgentsFuture<TerminalRun> {
        let persistence = self.core.persistence().clone();
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        let project_id = request.project_id.clone();
        Box::pin(async move {
            let _guard = persistence
                .admit_manual_execution(
                    &project_id,
                    &format!("manual-preflight:{project_id}"),
                    None,
                )
                .ok();
            runtime
                .spawn(async move { terminals.start_free_form(request).await })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("free-form agent worker interrupted: {error}"))
                })?
                .map_err(terminal_error)
        })
    }

    fn start_free_form_api(
        &self,
        request: StartFreeFormApiRunRequest,
    ) -> AgentsFuture<StartFreeFormApiRunResponse> {
        let core = Arc::clone(&self.core);
        Box::pin(async move {
            core.persistence()
                .start_free_form_api(request)
                .map_err(persistence_error)
        })
    }

    fn cancel_api_execution(&self, execution_id: String) -> AgentsFuture<bool> {
        let core = Arc::clone(&self.core);
        Box::pin(async move {
            core.persistence()
                .cancel_agent_api_execution(CancelAgentApiExecutionRequest { execution_id })
                .map(|response| response.cancelled)
                .map_err(persistence_error)
        })
    }

    fn upsert_free_form_binding(
        &self,
        request: UpsertFreeFormProviderRouteBindingRequest,
    ) -> AgentsFuture<FreeFormProviderRouteBinding> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.persistence()
                        .upsert_free_form_provider_route_binding(request)
                })
                .await
                .map_err(|error| UiCommandError::worker(error.to_string()))?
                .map(|response| response.binding)
                .map_err(persistence_error)
        })
    }

    fn resume_manual(&self, request: ResumeManualRunRequest) -> AgentsFuture<TerminalRun> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn(async move { terminals.resume_manual(request).await })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("worker de retomada interrompido: {error}"))
                })?
                .map_err(terminal_error)
        })
    }

    fn preview_resume(
        &self,
        project_id: String,
        source_run_id: String,
    ) -> AgentsFuture<Option<ikore_core::terminals::ResumePreview>> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn(async move { terminals.preview_resume(&project_id, &source_run_id).await })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("the change scan was interrupted: {error}"))
                })?
                .map(Some)
                .map_err(terminal_error)
        })
    }

    fn create_free_form(
        &self,
        request: CreateFreeFormSlotRequest,
    ) -> AgentsFuture<ikore_core::terminals::TerminalSlot> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || terminals.repository().create_free_form_slot(request))
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("free-form agent worker interrupted: {error}"))
                })?
                .map_err(terminal_error)
        })
    }

    fn update_free_form(
        &self,
        request: UpdateFreeFormSlotRequest,
    ) -> AgentsFuture<ikore_core::terminals::TerminalSlot> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || terminals.repository().update_free_form_slot(request))
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("free-form agent worker interrupted: {error}"))
                })?
                .map_err(terminal_error)
        })
    }

    fn delete_free_form(
        &self,
        project_id: String,
        slot_id: String,
        expected_version: u64,
    ) -> AgentsFuture<()> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    terminals.repository().delete_free_form_slot(
                        &project_id,
                        &slot_id,
                        expected_version,
                    )
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("free-form agent worker interrupted: {error}"))
                })?
                .map_err(terminal_error)
        })
    }

    fn reorder_free_form(&self, project_id: String, slot_ids: Vec<String>) -> AgentsFuture<()> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    terminals
                        .repository()
                        .reorder_free_form_slots(&project_id, &slot_ids)
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("ordering worker aborted: {error}"))
                })?
                .map_err(terminal_error)
        })
    }

    fn cancel(&self, run_id: String) -> AgentsFuture<bool> {
        let terminals = self.core.terminals();
        Box::pin(async move { Ok(terminals.cancel_run(&run_id)) })
    }

    fn events_tail(&self, run_id: String, limit: usize) -> AgentsFuture<Vec<TerminalEvent>> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || terminals.load_events_tail(&run_id, limit))
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("history worker aborted: {error}"))
                })?
                .map_err(terminal_error)
        })
    }

    fn run_changes(
        &self,
        project_id: String,
        job_id: String,
    ) -> AgentsFuture<Vec<crate::run_changes::RunFileChange>> {
        let core = Arc::clone(&self.core);
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.persistence()
                        .job_changes(&project_id, &job_id)
                        .map(|changes| {
                            changes
                                .iter()
                                .map(crate::run_changes::run_file_change)
                                .collect()
                        })
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("changes worker aborted: {error}"))
                })?
                .map_err(persistence_error)
        })
    }

    fn file_change(
        &self,
        project_id: String,
        artifact_id: String,
    ) -> AgentsFuture<Option<crate::run_changes::FileChangeDiff>> {
        let core = Arc::clone(&self.core);
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    let persistence = core.persistence();
                    let Some(change) = persistence.published_change(&project_id, &artifact_id)?
                    else {
                        return Ok(None);
                    };
                    // Without its authors the change is still worth reading.
                    let authors = crate::run_changes::replaced(&change)
                        .ok()
                        .and_then(|before| {
                            persistence
                                .publication_authors(
                                    &artifact_id,
                                    &change.relative_path,
                                    before,
                                    &change.after,
                                )
                                .ok()
                        })
                        .flatten();
                    Ok(Some(crate::run_changes::file_change_diff(
                        &change,
                        authors.as_deref(),
                    )))
                })
                .await
                .map_err(|error| UiCommandError::worker(format!("diff worker aborted: {error}")))?
                .map_err(persistence_error)
        })
    }

    fn clear_history(&self, project_id: String, role: Option<AgentRole>) -> AgentsFuture<usize> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || terminals.clear_history(&project_id, role))
                .await
                .map_err(|error| UiCommandError::worker(format!("clear worker aborted: {error}")))?
                .map_err(terminal_error)
        })
    }

    fn clear_slot_history(&self, project_id: String, slot_id: String) -> AgentsFuture<usize> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || terminals.clear_slot_history(&project_id, &slot_id))
                .await
                .map_err(|error| UiCommandError::worker(format!("clear worker aborted: {error}")))?
                .map_err(terminal_error)
        })
    }

    fn export_history(&self, project_id: String, run_id: String) -> AgentsFuture<String> {
        let terminals = self.core.terminals();
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    terminals
                        .repository()
                        .export_run_history(&project_id, &run_id)
                })
                .await
                .map_err(|error| UiCommandError::worker(format!("export worker aborted: {error}")))?
                .map(|path| path.to_string_lossy().into_owned())
                .map_err(terminal_error)
        })
    }

    fn export_api_execution(
        &self,
        project_id: String,
        target: AgentExecutionTarget,
        execution_id: String,
    ) -> AgentsFuture<String> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.persistence().export_agent_api_execution(
                        ikore_core::persistence_service::GetAgentApiExecutionSnapshotRequest {
                            project_id,
                            target,
                            execution_id,
                        },
                    )
                })
                .await
                .map_err(|error| UiCommandError::worker(format!("export worker aborted: {error}")))?
                .map(|path| path.to_string_lossy().into_owned())
                .map_err(persistence_error)
        })
    }

    fn resolve_fallback(
        &self,
        request: ResolveCliFallbackRequest,
    ) -> AgentsFuture<ResolveCliFallbackResponse> {
        let core = Arc::clone(&self.core);
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.persistence().resolve_cli_fallback(request))
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("worker de fallback interrompido: {error}"))
                })?
                .map_err(persistence_error)
        })
    }

    fn validate_fallback(
        &self,
        request: ValidateCliFallbackRequest,
    ) -> AgentsFuture<ValidateCliFallbackResponse> {
        let core = Arc::clone(&self.core);
        let runtime = self.core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn(async move { core.persistence().validate_cli_fallback(request).await })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("CLI validation worker interrupted: {error}"))
                })?
                .map_err(persistence_error)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CliModelPickerTarget {
    Canonical(AgentRole),
    FreeForm(String),
    Companion,
    /// A step of the pipeline being edited, by its place in the form.
    PipelineStep(usize),
    /// The stage verifier being created or edited in the side form.
    StageVerifier,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CliModelPickerState {
    pub(crate) target: CliModelPickerTarget,
    pub(crate) backend: CliBackend,
}

/// What an agent's synthesis shows under its header (feature 25, M1; before,
/// the tabs of ADR-040 M7, specification 12.2): the summary, or one drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AgentDetailTab {
    /// State, numbers and units; no drawer open.
    #[default]
    Summary,
    /// `Configure`: transport, backend, model, effort, session, API Mode.
    Configuration,
    /// The runs as a table; a row pins the dock on its run.
    History,
    /// `Run…`: the prompt for a manual run.
    Run,
}

impl AgentDetailTab {
    pub(crate) const ALL: [Self; 4] =
        [Self::Summary, Self::Configuration, Self::History, Self::Run];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Configuration => "configuration",
            Self::History => "history",
            Self::Run => "run",
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Summary => "Summary",
            Self::Configuration => "Configure",
            Self::History => "History",
            Self::Run => "Run…",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApiActivityFilter {
    All,
    Output,
    Lifecycle,
    Errors,
}

impl ApiActivityFilter {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Output => "output",
            Self::Lifecycle => "lifecycle",
            Self::Errors => "errors",
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::All => Self::Output,
            Self::Output => Self::Lifecycle,
            Self::Lifecycle => Self::Errors,
            Self::Errors => Self::All,
        }
    }

    pub(crate) fn accepts(self, line: &str) -> bool {
        match self {
            Self::All => true,
            Self::Output => line.starts_with("output · "),
            Self::Lifecycle => {
                line.starts_with("route · ")
                    || line.starts_with("attempt ")
                    || line.starts_with("completed · ")
                    || line.starts_with("resilience ")
            }
            Self::Errors => line.contains("failed") || line.contains("error"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum AgentIdentifier {
    Canonical(AgentRole),
    FreeForm(String),
    /// A step of one of the developer's pipelines (feature 25).
    PipelineStep {
        pipeline_id: String,
        step_id: String,
    },
    /// A stage verifier attached after a default stage (feature 25, M4).
    StageVerifier(String),
}

impl AgentIdentifier {
    /// The routing target of an agent the developer configures here; a
    /// pipeline step or stage verifier routes by its own definition.
    pub(crate) fn target(&self) -> Option<AgentExecutionTarget> {
        match self {
            Self::Canonical(role) => Some(AgentExecutionTarget::canonical(*role)),
            Self::FreeForm(slot_id) => Some(AgentExecutionTarget::free_form(slot_id.clone())),
            Self::PipelineStep { .. } | Self::StageVerifier(_) => None,
        }
    }

    pub(crate) fn stable_key(&self) -> String {
        match self.target() {
            Some(target) => target.stable_key(),
            None => crate::agent_dock::agent_key(self),
        }
    }

    pub(crate) fn from_target(target: &AgentExecutionTarget) -> Self {
        match target {
            AgentExecutionTarget::Canonical { agent_role } => Self::Canonical(*agent_role),
            AgentExecutionTarget::Ephemeral { agent_role, .. } => Self::Canonical(*agent_role),
            AgentExecutionTarget::FreeForm { slot_id } => Self::FreeForm(slot_id.clone()),
            AgentExecutionTarget::Automation { slot_id, .. } => Self::from_automation_slot(slot_id)
                .unwrap_or_else(|| Self::FreeForm(slot_id.clone())),
        }
    }

    /// The step (`automation:{project}:{pipeline}:{step}`) or stage verifier
    /// (`verifier:{project}:{verifier}`) behind an automation slot.
    pub(crate) fn from_automation_slot(slot_id: &str) -> Option<Self> {
        if let Some(rest) = slot_id.strip_prefix("automation:") {
            let mut parts = rest.split(':');
            let (_project, pipeline, step) = (parts.next()?, parts.next()?, parts.next()?);
            return (parts.next().is_none() && !pipeline.is_empty() && !step.is_empty()).then(
                || Self::PipelineStep {
                    pipeline_id: pipeline.to_owned(),
                    step_id: step.to_owned(),
                },
            );
        }
        if let Some(rest) = slot_id.strip_prefix("verifier:") {
            let mut parts = rest.split(':');
            let (project, verifier_id) = (parts.next()?, parts.next()?);
            return (parts.next().is_none() && !project.is_empty() && !verifier_id.is_empty())
                .then(|| Self::StageVerifier(verifier_id.to_owned()));
        }
        None
    }

    /// The agent a terminal run belongs to.
    pub(crate) fn of_run(run: &TerminalRun) -> Self {
        match (run.agent_role, &run.slot) {
            (Some(role), _) => Self::Canonical(role),
            (None, ikore_core::terminals::SessionSlot::Automation { id }) => {
                Self::from_automation_slot(id).unwrap_or_else(|| Self::FreeForm(id.clone()))
            }
            (None, _) => Self::FreeForm(run.slot_id.clone()),
        }
    }
}

/// Live events a run skipped: sequences after `after` and before `before`.
/// The panel re-reads them by range instead of reloading (ADR-037 M2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TerminalGap {
    pub(crate) run_id: String,
    pub(crate) after: u64,
    pub(crate) before: u64,
}

#[derive(Debug)]
pub(crate) struct AgentsModel {
    pub(crate) selected_agent: Option<AgentIdentifier>,
    pub(crate) snapshot: Option<TerminalsSnapshot>,
    pub(crate) fallbacks: Vec<CliFallbackCheckpoint>,
    pub(crate) free_form_bindings: Vec<FreeFormProviderRouteBinding>,
    pub(crate) events_by_run: HashMap<String, Vec<TerminalEvent>>,
    /// Per-execution 2 MiB bounded dock terminal buffer (`I5`, `N207`).
    pub(crate) dock_buffers: HashMap<String, ikore_core::terminals::DockTerminalBuffer>,
    pub(crate) selected_run_by_role: HashMap<AgentRole, String>,
    pub(crate) selected_run_by_slot: HashMap<String, String>,
    /// What each console shows, by surface key (ADR-040, M2).
    pub(crate) event_filters: HashMap<String, crate::agent_console::projection::ConsoleFilter>,
    /// The consoles' lists, following and selection, and the runs' blocks.
    pub(crate) consoles: crate::agent_console::model::Consoles,
    /// What each live run does now, from its pulses (ADR-040 M5).
    pub(crate) live: crate::agent_console::live::LiveActivity,
    /// The drawer the agent's synthesis shows (feature 25, M1).
    pub(crate) detail_tab: AgentDetailTab,
    /// Whether the synthesis column lists the archived free-form agents.
    pub(crate) show_archived: bool,
    /// What each finished stage run published, by run id (PI-Desktop PD6).
    pub(crate) run_changes: HashMap<String, crate::run_changes::RunChanges>,
    pub(crate) api_activity: HashMap<AgentIdentifier, Vec<String>>,
    pub(crate) api_filters: HashMap<String, ApiActivityFilter>,
    pub(crate) api_executions: HashMap<String, Vec<LlmExecutionListItem>>,
    pub(crate) quota_deltas: HashMap<String, Vec<ikore_core::quota::RunQuotaDelta>>,
    pub(crate) active_api_execution_by_slot: HashMap<String, String>,
    pub(crate) model_catalogs: HashMap<CliBackend, CliModelCatalogSnapshot>,
    pub(crate) active_model_picker: Option<CliModelPickerState>,
    pub(crate) catalog_loading_backend: Option<CliBackend>,
    pub(crate) catalog_error: Option<String>,
    /// Every CLI catalog is being read again, one after another, for the model-first lists.
    pub(crate) catalogs_refreshing: bool,
    pub(crate) viewer_enabled: bool,
    pub(crate) selected_api_target: Option<AgentIdentifier>,
    api_sequences: HashMap<String, u64>,
    /// A chrome-only snapshot is in flight. It must participate in the same admission gate as
    /// visible panel work so terminal bursts cannot start overlapping SQLite snapshots.
    quiet_snapshot_in_flight: bool,
    pub(crate) loading: bool,
    pub(crate) busy: bool,
    pub(crate) notice: Option<String>,
    pub(crate) error: Option<UiCommandError>,
    pub(crate) pending_fallback_cancel: Option<String>,
    pub(crate) pending_pipeline_cancel: Option<String>,
    pub(crate) pending_history_clear: Option<AgentRole>,
    pub(crate) pending_free_form_history_clear: Option<String>,
    pub(crate) pending_free_form_delete: Option<String>,
    /// The developer's pipelines (feature 25).
    pub(crate) pipelines: CustomPipelinesSnapshot,
    /// The pipeline whose synthesis is open (its box's title was clicked).
    pub(crate) selected_pipeline: Option<String>,
    /// The synthesis column lists the archived pipelines.
    pub(crate) show_archived_pipelines: bool,
    /// The synthesis column lists the global pipelines this project can add.
    pub(crate) show_global_pipelines: bool,
    /// The global pipeline whose `Trigger here` choices are open (M3).
    pub(crate) editing_pipeline_trigger: Option<String>,
    /// The run the pipeline's synthesis shows; the newest when `None`.
    pub(crate) selected_pipeline_run: Option<String>,
    /// A pipeline `Delete` waits for its confirmation.
    pub(crate) pending_pipeline_delete: Option<String>,
    /// Stage verifiers attached behind the default pipeline (feature 25, M4).
    pub(crate) verifiers: ikore_core::stage_verifiers::StageVerifiersSnapshot,
    /// A stage verifier `Delete` waits for its confirmation.
    pub(crate) pending_verifier_delete: Option<String>,
    /// Cached history runs per stage verifier, loaded on History drawer.
    pub(crate) verifier_runs:
        HashMap<String, Vec<ikore_core::stage_verifiers::StageVerifierRunView>>,
    pub(crate) generation: u64,
}

impl Default for AgentsModel {
    fn default() -> Self {
        Self {
            selected_agent: None,
            snapshot: None,
            fallbacks: Vec::new(),
            free_form_bindings: Vec::new(),
            events_by_run: HashMap::new(),
            dock_buffers: HashMap::new(),
            selected_run_by_role: HashMap::new(),
            selected_run_by_slot: HashMap::new(),
            event_filters: HashMap::new(),
            consoles: crate::agent_console::model::Consoles::default(),
            live: crate::agent_console::live::LiveActivity::default(),
            detail_tab: AgentDetailTab::default(),
            show_archived: false,
            run_changes: HashMap::new(),
            api_activity: HashMap::new(),
            api_filters: HashMap::new(),
            api_executions: HashMap::new(),
            quota_deltas: HashMap::new(),
            active_api_execution_by_slot: HashMap::new(),
            model_catalogs: HashMap::new(),
            active_model_picker: None,
            catalog_loading_backend: None,
            catalog_error: None,
            catalogs_refreshing: false,
            viewer_enabled: true,
            selected_api_target: None,
            api_sequences: HashMap::new(),
            quiet_snapshot_in_flight: false,
            loading: false,
            busy: false,
            notice: None,
            error: None,
            pending_fallback_cancel: None,
            pending_pipeline_cancel: None,
            pending_history_clear: None,
            pending_free_form_history_clear: None,
            pending_free_form_delete: None,
            pipelines: CustomPipelinesSnapshot::default(),
            selected_pipeline: None,
            show_archived_pipelines: false,
            show_global_pipelines: false,
            editing_pipeline_trigger: None,
            selected_pipeline_run: None,
            pending_pipeline_delete: None,
            verifiers: ikore_core::stage_verifiers::StageVerifiersSnapshot::default(),
            pending_verifier_delete: None,
            verifier_runs: HashMap::new(),
            generation: 0,
        }
    }
}

impl AgentsModel {
    /// Number of canonical/free-form agents with at least one failed run in their recent history.
    /// Feeds the Agent tab's attention badge (see the UI flow plan Part 4.4). Deliberately checks
    /// the whole `recent_runs` buffer rather than assuming it's ordered newest-first, so an agent
    /// that has since recovered may still count until its history ages out.
    pub(crate) fn failed_agent_count(&self) -> usize {
        let Some(snapshot) = &self.snapshot else {
            return 0;
        };
        let has_failure = |runs: &[ikore_core::terminals::TerminalRun]| {
            runs.iter()
                .any(|run| run.status == ikore_core::terminals::TerminalRunStatus::Failed)
        };
        snapshot
            .agents
            .iter()
            .filter(|agent| has_failure(&agent.recent_runs))
            .count()
            + snapshot
                .free_form_slots
                .iter()
                .filter(|slot| has_failure(&slot.recent_runs))
                .count()
    }

    pub(crate) fn begin(&mut self, loading: bool) -> u64 {
        self.generation = self.generation.saturating_add(1);
        self.quiet_snapshot_in_flight = false;
        self.loading = loading;
        self.busy = !loading;
        self.error = None;
        self.notice = None;
        self.generation
    }

    /// Starts a background snapshot read that leaves `loading`/`busy`/`error` untouched: the
    /// shell chrome (header, context rail, footer) refreshes while another view owns the panel,
    /// so the Agents panel must not flicker into its loading state.
    pub(crate) fn begin_quiet(&mut self) -> u64 {
        self.generation = self.generation.saturating_add(1);
        self.quiet_snapshot_in_flight = true;
        self.generation
    }

    /// `true` while a loud read or an operation is in flight; a quiet refresh yields to it so a
    /// later generation never swallows the operation's result or error.
    pub(crate) fn in_flight(&self) -> bool {
        self.loading || self.busy || self.quiet_snapshot_in_flight
    }

    pub(crate) fn apply_snapshot(
        &mut self,
        generation: u64,
        snapshot: AgentsDashboardSnapshot,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.quiet_snapshot_in_flight = false;
        self.loading = false;
        self.busy = false;
        if self
            .snapshot
            .as_ref()
            .is_some_and(|current| current.project_id != snapshot.terminals.project_id)
        {
            self.model_catalogs.clear();
            self.active_model_picker = None;
            self.selected_agent = None;
            self.events_by_run.clear();
            self.consoles = crate::agent_console::model::Consoles::default();
            self.live = crate::agent_console::live::LiveActivity::default();
        }
        // A UI that opens mid-run learns what each live run did last (ADR-040 M5).
        self.live
            .seed(&snapshot.live_activity, std::time::Instant::now());
        // The snapshot is merged into what live events already brought, so a
        // quiet refresh never drops an event that arrived while it was read
        // (ADR-040, M1).
        for agent in &snapshot.terminals.agents {
            if let Some(run) = agent.recent_runs.first() {
                let selected = self
                    .selected_run_by_role
                    .get(&agent.config.agent_role)
                    .filter(|run_id| agent.recent_runs.iter().any(|run| &run.id == *run_id))
                    .cloned()
                    .unwrap_or_else(|| run.id.clone());
                self.selected_run_by_role
                    .insert(agent.config.agent_role, selected);
                self.merge_events(&run.id, agent.recent_events.clone());
            } else {
                self.selected_run_by_role.remove(&agent.config.agent_role);
            }
        }
        for free_form in &snapshot.terminals.free_form_slots {
            if let Some(run) = free_form.recent_runs.first() {
                let selected = self
                    .selected_run_by_slot
                    .get(&free_form.slot.id)
                    .filter(|run_id| free_form.recent_runs.iter().any(|run| &run.id == *run_id))
                    .cloned()
                    .unwrap_or_else(|| run.id.clone());
                self.selected_run_by_slot
                    .insert(free_form.slot.id.clone(), selected);
                self.merge_events(&run.id, free_form.recent_events.clone());
            } else {
                self.selected_run_by_slot.remove(&free_form.slot.id);
            }
        }
        for free_form in snapshot
            .terminals
            .archived_free_form_slots
            .iter()
            .chain(&snapshot.terminals.automation_slots)
        {
            if let Some(run) = free_form.recent_runs.first() {
                self.merge_events(&run.id, free_form.recent_events.clone());
            }
        }
        // Only runs the snapshot no longer lists, and no selection shows, go.
        let referenced = snapshot
            .terminals
            .agents
            .iter()
            .flat_map(|agent| &agent.recent_runs)
            .chain(
                snapshot
                    .terminals
                    .free_form_slots
                    .iter()
                    .chain(&snapshot.terminals.archived_free_form_slots)
                    .chain(&snapshot.terminals.automation_slots)
                    .flat_map(|slot| &slot.recent_runs),
            )
            .map(|run| run.id.as_str())
            .chain(self.selected_run_by_role.values().map(String::as_str))
            .chain(self.selected_run_by_slot.values().map(String::as_str))
            .map(str::to_owned)
            .collect::<std::collections::HashSet<_>>();
        self.events_by_run
            .retain(|run_id, _| referenced.contains(run_id));
        let buffered = &self.events_by_run;
        self.consoles
            .retain_runs(|run_id| buffered.contains_key(run_id));
        self.fallbacks = snapshot.fallbacks;
        self.free_form_bindings = snapshot.free_form_bindings;
        self.api_executions = snapshot.api_executions;
        self.quota_deltas = snapshot.quota_deltas;
        if self
            .pending_fallback_cancel
            .as_ref()
            .is_some_and(|checkpoint_id| {
                !self
                    .fallbacks
                    .iter()
                    .any(|fallback| &fallback.checkpoint_id == checkpoint_id)
            })
        {
            self.pending_fallback_cancel = None;
        }
        if self
            .pending_pipeline_cancel
            .as_ref()
            .is_some_and(|pulsation_id| {
                !snapshot.terminals.agents.iter().any(|agent| {
                    agent.recent_runs.iter().any(|run| {
                        run.pulsation_id.as_deref() == Some(pulsation_id.as_str())
                            && matches!(
                                run.status,
                                ikore_core::terminals::TerminalRunStatus::Queued
                                    | ikore_core::terminals::TerminalRunStatus::Starting
                                    | ikore_core::terminals::TerminalRunStatus::Running
                            )
                    })
                })
            })
        {
            self.pending_pipeline_cancel = None;
        }
        self.pipelines = snapshot.pipelines;
        self.verifiers = snapshot.verifiers;
        self.reconcile_selection(&snapshot.terminals);
        self.snapshot = Some(snapshot.terminals);
        true
    }

    pub(crate) fn verifier(
        &self,
        id: &str,
    ) -> Option<&ikore_core::stage_verifiers::StageVerifierView> {
        self.verifiers.verifiers.iter().find(|v| v.id == id)
    }

    /// The terminal slot of a stage verifier, when it ran.
    pub(crate) fn verifier_slot(
        &self,
        verifier_id: &str,
    ) -> Option<&ikore_core::terminals::FreeFormTerminalSnapshot> {
        self.snapshot
            .as_ref()?
            .automation_slots
            .iter()
            .find(|slot| {
                AgentIdentifier::from_automation_slot(&slot.slot.id)
                    == Some(AgentIdentifier::StageVerifier(verifier_id.to_owned()))
            })
    }

    pub(crate) fn verifier_tab_label(&self, verifier_id: &str) -> String {
        match self.verifier(verifier_id) {
            Some(verifier) => {
                ikore_core::stage_verifiers::verifier_tab_label(&verifier.stage, &verifier.label)
            }
            None => self.verifier_slot(verifier_id).map_or_else(
                || "Stage verifier".to_owned(),
                |slot| slot.slot.label.clone(),
            ),
        }
    }

    /// A pipeline the project shows, by id.
    pub(crate) fn pipeline(
        &self,
        id: &str,
    ) -> Option<&ikore_core::custom_pipelines::CustomPipelineView> {
        self.pipelines
            .pipelines
            .iter()
            .chain(&self.pipelines.archived)
            .find(|pipeline| pipeline.id == id)
    }

    /// The terminal slot of a pipeline step, when it ran.
    pub(crate) fn automation_slot(
        &self,
        pipeline_id: &str,
        step_id: &str,
    ) -> Option<&ikore_core::terminals::FreeFormTerminalSnapshot> {
        self.snapshot
            .as_ref()?
            .automation_slots
            .iter()
            .find(|slot| {
                AgentIdentifier::from_automation_slot(&slot.slot.id).is_some_and(|agent| {
                    agent
                        == AgentIdentifier::PipelineStep {
                            pipeline_id: pipeline_id.to_owned(),
                            step_id: step_id.to_owned(),
                        }
                })
            })
    }

    /// `{pipeline} · {step}`, from the current pipeline, else the slot.
    pub(crate) fn pipeline_step_label(&self, pipeline_id: &str, step_id: &str) -> String {
        match self.pipeline(pipeline_id) {
            Some(pipeline) => {
                let step = pipeline
                    .definition
                    .steps
                    .iter()
                    .find(|step| step.id() == step_id)
                    .map_or(step_id, |step| step.label());
                ikore_core::custom_pipelines::automation_slot_label(&pipeline.name, step)
            }
            None => self.automation_slot(pipeline_id, step_id).map_or_else(
                || "Pipeline step".to_owned(),
                |slot| slot.slot.label.clone(),
            ),
        }
    }

    /// The synthesis stays on its agent while the agent is on the canvas.
    /// Nothing is chosen for the developer (feature 25, M1): with no node
    /// clicked, the canvas takes the whole page. An archived free-form agent
    /// leaves the canvas, and its synthesis closes.
    fn reconcile_selection(&mut self, snapshot: &TerminalsSnapshot) {
        let valid = match self.selected_agent.as_ref() {
            Some(AgentIdentifier::Canonical(role)) => snapshot
                .agents
                .iter()
                .any(|agent| agent.config.agent_role == *role),
            Some(AgentIdentifier::FreeForm(id)) => snapshot
                .free_form_slots
                .iter()
                .any(|slot| slot.slot.id == *id),
            Some(AgentIdentifier::PipelineStep {
                pipeline_id,
                step_id,
            }) => self.pipelines.pipelines.iter().any(|pipeline| {
                pipeline.id == *pipeline_id
                    && pipeline
                        .definition
                        .steps
                        .iter()
                        .any(|step| step.id() == step_id)
            }),
            Some(AgentIdentifier::StageVerifier(id)) => {
                self.verifiers.enabled_by_labs
                    && self.verifiers.verifiers.iter().any(|v| &v.id == id)
            }
            None => true,
        };
        if self.selected_pipeline.as_ref().is_some_and(|id| {
            !self
                .pipelines
                .pipelines
                .iter()
                .any(|pipeline| &pipeline.id == id)
        }) {
            self.selected_pipeline = None;
            self.selected_pipeline_run = None;
        }
        if !valid {
            self.active_model_picker = None;
            self.selected_agent = None;
            self.detail_tab = AgentDetailTab::default();
        }
    }

    pub(crate) fn apply_model_catalog(&mut self, catalog: CliModelCatalogSnapshot) {
        self.catalog_loading_backend = None;
        self.catalog_error = None;
        self.model_catalogs.insert(catalog.backend, catalog);
    }

    pub(crate) fn apply_run_events(
        &mut self,
        generation: u64,
        role: AgentRole,
        run_id: String,
        events: Vec<TerminalEvent>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.busy = false;
        self.consoles.invalidate(&run_id);
        self.events_by_run.insert(run_id.clone(), events);
        self.selected_run_by_role.insert(role, run_id);
        true
    }

    pub(crate) fn apply_slot_run_events(
        &mut self,
        generation: u64,
        slot_id: String,
        run_id: String,
        events: Vec<TerminalEvent>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.busy = false;
        self.consoles.invalidate(&run_id);
        self.events_by_run.insert(run_id.clone(), events);
        self.selected_run_by_slot.insert(slot_id, run_id);
        true
    }

    pub(crate) fn fail(&mut self, generation: u64, error: UiCommandError) -> bool {
        if generation != self.generation {
            return false;
        }
        self.quiet_snapshot_in_flight = false;
        self.loading = false;
        self.busy = false;
        self.error = Some(error);
        true
    }

    /// Applies one live event; returns the range it skipped, if any, for a
    /// ranged re-read (ADR-037 M2).
    pub(crate) fn record_event(&mut self, envelope: TerminalEventEnvelope) -> Option<TerminalGap> {
        let snapshot = self.snapshot.as_mut()?;
        if snapshot.project_id != envelope.project_id {
            return None;
        }
        let role = envelope.agent_role;
        let slot_id = envelope.run.slot_id.clone();
        let run_id = envelope.run_id.clone();
        let run_is_active = envelope.run.status.is_active();
        let run_ended = envelope.run.status.is_terminal();
        if let Some(role) = role {
            let agent = snapshot
                .agents
                .iter_mut()
                .find(|agent| agent.config.agent_role == role)?;
            upsert_recent_run(&mut agent.recent_runs, envelope.run);
            if run_is_active || !self.selected_run_by_role.contains_key(&role) {
                self.selected_run_by_role.insert(role, run_id.clone());
            }
        } else {
            let free_form = snapshot
                .free_form_slots
                .iter_mut()
                .find(|free_form| free_form.slot.id == slot_id)?;
            upsert_recent_run(&mut free_form.recent_runs, envelope.run);
            if run_is_active || !self.selected_run_by_slot.contains_key(&slot_id) {
                self.selected_run_by_slot.insert(slot_id, run_id.clone());
            }
        }
        let events = self.events_by_run.entry(run_id.clone()).or_default();
        let after = events.last().map_or(0, |event| event.sequence);
        let gap = (envelope.sequence > after.saturating_add(1)).then_some(TerminalGap {
            run_id,
            after,
            before: envelope.sequence,
        });
        if events
            .last()
            .is_none_or(|event| event.sequence < envelope.sequence)
        {
            // The run's persisted actions take the provisional ones' place, and
            // a run that ended is not live any more (ADR-040 M5, 5.6).
            if matches!(
                envelope.event.detail,
                Some(
                    ikore_core::terminals::EventDetailV1::ActionCall { .. }
                        | ikore_core::terminals::EventDetailV1::ActionResult { .. }
                        | ikore_core::terminals::EventDetailV1::Withheld { .. }
                )
            ) {
                self.live.clear_provisional(&envelope.run_id);
            }
            if run_ended {
                self.live.finish(&envelope.run_id);
            }
            self.consoles.append(&envelope.run_id, &envelope.event);
            self.dock_buffers
                .entry(envelope.run_id.clone())
                .or_default()
                .push_chunk(
                    ikore_core::terminals::DockStream::from_stream_name(
                        envelope.event.stream.as_deref(),
                    ),
                    &envelope.event.content,
                );
            events.push(envelope.event);
            if events.len() > 500 {
                events.drain(..events.len() - 500);
            }
            // Enforce the same 2 MiB pending ceiling on the retained event vec (`I5`).
            let mut total_bytes: usize = events.iter().map(|ev| ev.content.len()).sum();
            while total_bytes > ikore_core::terminals::DOCK_MAX_PENDING_BYTES && events.len() > 1 {
                let removed = events.remove(0);
                total_bytes = total_bytes.saturating_sub(removed.content.len());
            }
        }
        gap
    }

    /// Merges events a ranged re-read returned into the run's buffer, in
    /// sequence order and once each, keeping the newest 500. Only an event
    /// that lands before the buffer's last one makes the console project the
    /// run again; newer ones it reads as appended.
    pub(crate) fn merge_events(&mut self, run_id: &str, missing: Vec<TerminalEvent>) {
        let events = self.events_by_run.entry(run_id.to_owned()).or_default();
        let last = events.last().map(|event| event.sequence);
        let inserted_before_last = missing.iter().any(|event| {
            last.is_some_and(|last| event.sequence < last)
                && events
                    .binary_search_by_key(&event.sequence, |held| held.sequence)
                    .is_err()
        });
        events.extend(missing);
        events.sort_by_key(|event| event.sequence);
        events.dedup_by_key(|event| event.sequence);
        if events.len() > 500 {
            events.drain(..events.len() - 500);
        }
        if inserted_before_last {
            self.consoles.invalidate(run_id);
        }
    }

    pub(crate) fn record_llm(&mut self, envelope: &LlmEventEnvelope) -> bool {
        self.record_llm_batch(std::slice::from_ref(envelope))
    }

    /// Current v2 events contain completed, sanitized model text. Batch it for
    /// painting; legacy token fragments are omitted because paint boundaries
    /// cannot establish where a secret ends.
    pub(crate) fn record_llm_batch(&mut self, envelopes: &[LlmEventEnvelope]) -> bool {
        let mut gap = false;
        let mut pending_output = HashMap::<AgentIdentifier, String>::new();

        for envelope in envelopes {
            if !self.viewer_enabled {
                continue;
            }
            let Some(context) = envelope.context.as_ref() else {
                continue;
            };
            if self
                .snapshot
                .as_ref()
                .is_none_or(|snapshot| snapshot.project_id != context.project_id)
            {
                continue;
            }
            let identifier = AgentIdentifier::from_target(&context.target);
            let last = self
                .api_sequences
                .entry(envelope.execution_id.clone())
                .or_default();
            if envelope.sequence <= *last {
                continue;
            }
            gap |= envelope.sequence > last.saturating_add(1);
            *last = envelope.sequence;
            if let AgentExecutionTarget::FreeForm { slot_id } = &context.target {
                if matches!(&envelope.event, LlmStreamEvent::RouteStarted { .. }) {
                    self.active_api_execution_by_slot
                        .insert(slot_id.clone(), envelope.execution_id.clone());
                }
                if matches!(
                    &envelope.event,
                    LlmStreamEvent::RouteCompleted { .. } | LlmStreamEvent::RouteFailed { .. }
                ) {
                    self.active_api_execution_by_slot.remove(slot_id);
                }
            }

            if let LlmStreamEvent::TokenDelta { text } = &envelope.event {
                if envelope.protocol_version < 2 {
                    self.flush_api_output(&identifier, pending_output.remove(&identifier));
                    let notice = "output · [Legacy API output omitted: complete sanitized content is unavailable.]";
                    if self
                        .api_activity
                        .get(&identifier)
                        .and_then(|lines| lines.last())
                        .is_none_or(|line| line != notice)
                    {
                        self.push_api_activity(identifier, notice.into());
                    }
                } else {
                    pending_output.entry(identifier).or_default().push_str(text);
                }
                continue;
            }
            self.flush_api_output(&identifier, pending_output.remove(&identifier));
            let line = match &envelope.event {
                LlmStreamEvent::RouteStarted { route_id } => format!(
                    "route · {route_id} · execution {} · pulsation {} · job {}",
                    envelope.execution_id.chars().take(8).collect::<String>(),
                    context.pulsation_id.as_deref().unwrap_or("—"),
                    context.job_id.as_deref().unwrap_or("—")
                ),
                LlmStreamEvent::AttemptStarted {
                    provider_id,
                    model,
                    ordinal,
                    ..
                } => format!("attempt {ordinal} · {provider_id} · {model}"),
                LlmStreamEvent::AttemptFailed { error_code, .. } => {
                    format!("attempt failed · {error_code}")
                }
                LlmStreamEvent::RouteCompleted {
                    provider_id, model, ..
                } => format!("completed · {provider_id} · {model}"),
                LlmStreamEvent::RouteFailed { error_code, .. } => {
                    format!("route failed · {error_code}")
                }
                LlmStreamEvent::ResilienceChanged {
                    scope, to_state, ..
                } => format!("resilience {scope} · {to_state}"),
                LlmStreamEvent::TokenDelta { .. } => unreachable!("token deltas are handled above"),
            };
            self.push_api_activity(
                identifier,
                ikore_core::sanitization::sanitized_observation(&line),
            );
            if matches!(
                &envelope.event,
                LlmStreamEvent::RouteCompleted { .. } | LlmStreamEvent::RouteFailed { .. }
            ) {
                self.api_sequences.remove(&envelope.execution_id);
            }
        }
        for (identifier, output) in pending_output {
            self.flush_api_output(&identifier, Some(output));
        }
        gap
    }

    fn flush_api_output(&mut self, identifier: &AgentIdentifier, output: Option<String>) {
        let Some(output) = output.filter(|output| !output.is_empty()) else {
            return;
        };
        // Decode contextual/nested JSON before adding viewer chrome or cutting
        // the visible tail, which would otherwise hide its assignment context.
        let output = ikore_core::sanitization::sanitized_observation(&output);
        let activity = self.api_activity.entry(identifier.clone()).or_default();
        let target = if activity
            .last()
            .is_some_and(|line| line.starts_with("output · "))
        {
            activity.last_mut().expect("checked above")
        } else {
            activity.push("output · ".into());
            activity.last_mut().expect("just pushed")
        };
        target.push_str(&output);
        if target.chars().count() > 64 * 1024 {
            *target = target.chars().take(64 * 1024).collect();
            target.push_str("\n[visible output truncated]");
        }
        *target = ikore_core::sanitization::sanitized_observation(target);
        if activity.len() > 200 {
            activity.drain(..activity.len() - 200);
        }
    }

    fn push_api_activity(&mut self, identifier: AgentIdentifier, line: String) {
        let activity = self.api_activity.entry(identifier).or_default();
        activity.push(line);
        if activity.len() > 200 {
            activity.drain(..activity.len() - 200);
        }
    }

    pub(crate) fn apply_started_api_run(
        &mut self,
        generation: u64,
        slot_id: String,
        execution_id: String,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.busy = false;
        self.active_api_execution_by_slot
            .insert(slot_id, execution_id);
        self.notice = Some("FreeForm API execution started.".into());
        true
    }

    pub(crate) fn apply_config(
        &mut self,
        generation: u64,
        updated: ikore_core::terminals::CliAgentConfig,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.busy = false;
        let Some(snapshot) = self.snapshot.as_mut() else {
            return false;
        };
        let Some(agent) = snapshot
            .agents
            .iter_mut()
            .find(|agent| agent.config.agent_role == updated.agent_role)
        else {
            return false;
        };
        agent.config = updated;
        self.notice = Some("Agent configuration updated.".into());
        true
    }

    pub(crate) fn apply_started_run(&mut self, generation: u64, run: TerminalRun) -> bool {
        if generation != self.generation {
            return false;
        }
        self.busy = false;
        let Some(snapshot) = self.snapshot.as_mut() else {
            return false;
        };
        if let Some(role) = run.agent_role {
            let Some(agent) = snapshot
                .agents
                .iter_mut()
                .find(|agent| agent.config.agent_role == role)
            else {
                return false;
            };
            agent.recent_runs.insert(0, run.clone());
            self.selected_run_by_role.insert(role, run.id.clone());
        } else {
            let Some(free_form) = snapshot
                .free_form_slots
                .iter_mut()
                .find(|free_form| free_form.slot.id == run.slot_id)
            else {
                return false;
            };
            free_form.recent_runs.insert(0, run.clone());
            self.selected_run_by_slot
                .insert(run.slot_id.clone(), run.id.clone());
        }
        self.consoles.invalidate(&run.id);
        self.events_by_run.insert(run.id, Vec::new());
        self.notice = Some("Manual execution started.".into());
        true
    }
}

fn upsert_recent_run(runs: &mut Vec<TerminalRun>, run: TerminalRun) {
    if let Some(existing) = runs.iter_mut().find(|existing| existing.id == run.id) {
        *existing = run;
    } else {
        runs.insert(0, run);
        runs.truncate(20);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ikore_core::llm::AgentExecutionContext;
    use ikore_core::terminals::{
        AgentExecutionMode, AgentTerminalSnapshot, CliAgentConfig, CliBackend,
        CliModelSelectionSource, ExecutionOrigin, TerminalEventKind, TerminalRunStatus,
        ThinkingLevel,
    };

    #[test]
    fn ephemeral_targets_remain_attached_to_the_visible_canonical_agent() {
        assert_eq!(
            AgentIdentifier::from_target(&AgentExecutionTarget::ephemeral(
                "ephemeral:execution-1:unit-1",
                AgentRole::BackendAgent,
            )),
            AgentIdentifier::Canonical(AgentRole::BackendAgent)
        );
    }

    fn run(status: TerminalRunStatus) -> TerminalRun {
        TerminalRun {
            id: "run-1".into(),
            project_id: "project-1".into(),
            slot: ikore_core::terminals::SessionSlot::Canonical {
                agent_role: AgentRole::BackendAgent,
            },
            slot_id: "canonical:project-1:backend_agent".into(),
            agent_role: Some(AgentRole::BackendAgent),
            origin: ExecutionOrigin::Pipeline,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: Some(CliBackend::Codex),
            model: None,
            requested_model_profile: None,
            model_source: CliModelSelectionSource::Default,
            observed_model: None,
            native_session_id: None,
            pulsation_id: Some("pulse-1".into()),
            job_id: Some("job-1".into()),
            agent_run_id: None,
            llm_execution_id: Some("llm-1".into()),
            status,
            exit_code: None,
            error_code: None,
            error_message: None,
            created_at: "2026-01-01T00:00:00Z".into(),
            started_at: None,
            finished_at: None,
            updated_at: "2026-01-01T00:00:00Z".into(),
            deadline_at: None,
            termination_reason: None,
            output_bytes: 0,
            event_count: 0,
            workspace_snapshot_hash: None,
            launch_identity_sha256: None,
            detected_cli_version: None,
            adapter_contract_version: 1,
            parent_run_id: None,
            continuation_reason: None,
            session_fingerprint: None,
            observation_trial_id: None,
        }
    }

    #[test]
    fn a_model_change_continues_the_session_in_a_new_one() {
        use crate::agents_view::session_continuation;

        let mut finished = run(TerminalRunStatus::Completed);
        finished.model = Some("gpt-5".into());
        finished.native_session_id = Some("session-1".into());
        finished.session_fingerprint = Some("fingerprint-1".into());
        // Same backend and model: a native resume, which the CLI must offer.
        assert_eq!(
            session_continuation(&finished, CliBackend::Codex, Some("gpt-5"), true, true),
            (true, false)
        );
        assert_eq!(
            session_continuation(&finished, CliBackend::Codex, Some("gpt-5"), false, true),
            (false, false)
        );
        // Another model or backend: a new session, which needs the CLI ready.
        assert_eq!(
            session_continuation(
                &finished,
                CliBackend::Codex,
                Some("gpt-5-mini"),
                false,
                true
            ),
            (true, true)
        );
        assert_eq!(
            session_continuation(&finished, CliBackend::Claude, Some("gpt-5"), true, false),
            (false, true)
        );
        // A run still going, or one that never opened a session, cannot go on.
        let running = TerminalRun {
            status: TerminalRunStatus::Running,
            ..finished.clone()
        };
        assert!(!session_continuation(&running, CliBackend::Claude, None, true, true).0);
        let sessionless = TerminalRun {
            native_session_id: None,
            ..finished
        };
        assert!(!session_continuation(&sessionless, CliBackend::Claude, None, true, true).0);
    }

    fn event_envelope(status: TerminalRunStatus, sequence: u64) -> TerminalEventEnvelope {
        TerminalEventEnvelope {
            protocol_version: 2,
            project_id: "project-1".into(),
            agent_role: Some(AgentRole::BackendAgent),
            run_id: "run-1".into(),
            sequence,
            run: run(status),
            event: TerminalEvent {
                id: format!("event-{sequence}"),
                run_id: "run-1".into(),
                sequence,
                kind: TerminalEventKind::System,
                stream: None,
                content: "status".into(),
                redaction_count: 0,
                redaction_categories: Vec::new(),
                created_at: "2026-01-01T00:00:00Z".into(),
                detail: None,
                observed_at: None,
            },
        }
    }

    fn model() -> AgentsModel {
        let mut model = AgentsModel::default();
        model.snapshot = Some(TerminalsSnapshot {
            project_id: "project-1".into(),
            agents: vec![AgentTerminalSnapshot {
                config: CliAgentConfig {
                    project_id: "project-1".into(),
                    agent_role: AgentRole::BackendAgent,
                    execution_mode: AgentExecutionMode::CliProcess,
                    backend: CliBackend::Codex,
                    model: None,
                    model_profile: None,
                    model_source: CliModelSelectionSource::Default,
                    thinking_level: ThinkingLevel::Default,
                    custom_executable: None,
                    custom_args: Vec::new(),
                    custom_risk_ack: false,
                    cli_silence_timeout_ms: None,
                    version: 1,
                    created_at: "2026-01-01T00:00:00Z".into(),
                    updated_at: "2026-01-01T00:00:00Z".into(),
                },
                recent_runs: Vec::new(),
                recent_events: Vec::new(),
            }],
            free_form_slots: Vec::new(),
            archived_free_form_slots: Vec::new(),
            automation_slots: Vec::new(),
            discovery: Vec::new(),
        });
        model
    }

    /// Feature 25, M1: nothing is chosen for the developer; a chosen agent
    /// survives a refresh, and one that left the canvas closes the synthesis.
    #[test]
    fn selection_survives_refresh_and_closes_when_an_agent_disappears() {
        let mut model = model();
        let snapshot = model.snapshot.clone().unwrap();
        model.reconcile_selection(&snapshot);
        assert_eq!(model.selected_agent, None);
        model.selected_agent = Some(AgentIdentifier::FreeForm("deleted-slot".into()));
        model.detail_tab = AgentDetailTab::History;
        model.reconcile_selection(&snapshot);
        assert_eq!(model.selected_agent, None);
        assert_eq!(model.detail_tab, AgentDetailTab::Summary);
        model.selected_agent = Some(AgentIdentifier::Canonical(AgentRole::BackendAgent));
        model.reconcile_selection(&snapshot);
        assert_eq!(
            model.selected_agent,
            Some(AgentIdentifier::Canonical(AgentRole::BackendAgent))
        );
        let generation = model.begin(true);
        assert!(model.apply_snapshot(
            generation,
            AgentsDashboardSnapshot {
                terminals: snapshot,
                fallbacks: vec![],
                free_form_bindings: vec![],
                api_executions: HashMap::new(),
                quota_deltas: Default::default(),
                live_activity: Vec::new(),
                pipelines: Default::default(),
                verifiers: Default::default(),
            }
        ));
        assert_eq!(
            model.selected_agent,
            Some(AgentIdentifier::Canonical(AgentRole::BackendAgent))
        );
        let mut empty = model.snapshot.clone().unwrap();
        empty.agents.clear();
        model.reconcile_selection(&empty);
        assert_eq!(model.selected_agent, None);
    }

    #[test]
    fn quiet_snapshot_blocks_an_overlapping_quiet_refresh() {
        let mut model = model();
        assert!(!model.in_flight());
        let generation = model.begin_quiet();
        assert!(model.in_flight());
        assert!(model.apply_snapshot(
            generation,
            AgentsDashboardSnapshot {
                terminals: model.snapshot.clone().unwrap(),
                fallbacks: vec![],
                free_form_bindings: vec![],
                api_executions: HashMap::new(),
                quota_deltas: Default::default(),
                live_activity: Vec::new(),
                pipelines: Default::default(),
                verifiers: Default::default(),
            }
        ));
        assert!(!model.in_flight());
    }

    #[test]
    fn live_terminal_events_insert_select_and_update_automatic_run() {
        let mut model = model();
        assert!(
            model
                .record_event(event_envelope(TerminalRunStatus::Running, 1))
                .is_none()
        );
        assert_eq!(
            model.selected_run_by_role.get(&AgentRole::BackendAgent),
            Some(&"run-1".to_string())
        );
        assert!(
            model
                .record_event(event_envelope(TerminalRunStatus::Completed, 2))
                .is_none()
        );
        let agent = &model.snapshot.as_ref().unwrap().agents[0];
        assert_eq!(agent.recent_runs[0].status, TerminalRunStatus::Completed);
        assert_eq!(model.events_by_run["run-1"].len(), 2);
    }

    #[test]
    fn live_terminal_events_report_sequence_gaps() {
        let mut model = model();
        let gap = model
            .record_event(event_envelope(TerminalRunStatus::Running, 3))
            .expect("events 1 and 2 are missing");
        assert_eq!(
            (gap.run_id.as_str(), gap.after, gap.before),
            ("run-1", 0, 3)
        );
    }

    /// ADR-040 M1: a snapshot read while live events kept arriving merges with
    /// them instead of replacing the buffer, and keeps the newest 500.
    #[test]
    fn apply_snapshot_merges_live_events() {
        let mut model = model();
        let generation = model.begin_quiet();
        // Live events 498..=502 arrive while the snapshot is being read.
        for sequence in 498..=502 {
            model.record_event(event_envelope(TerminalRunStatus::Running, sequence));
        }
        let mut terminals = model.snapshot.clone().unwrap();
        terminals.agents[0].recent_runs = vec![run(TerminalRunStatus::Running)];
        // The snapshot's tail ends at 500: it was read before 501 and 502.
        terminals.agents[0].recent_events = (1..=500)
            .map(|sequence| event_envelope(TerminalRunStatus::Running, sequence).event)
            .collect();
        assert!(model.apply_snapshot(
            generation,
            AgentsDashboardSnapshot {
                terminals,
                fallbacks: vec![],
                free_form_bindings: vec![],
                api_executions: HashMap::new(),
                quota_deltas: Default::default(),
                live_activity: Vec::new(),
                pipelines: Default::default(),
                verifiers: Default::default(),
            }
        ));
        let sequences = model.events_by_run["run-1"]
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>();
        assert_eq!(sequences, (3..=502).collect::<Vec<_>>());
    }

    /// Runs neither the snapshot nor a selection references leave memory; a
    /// selected older run stays.
    #[test]
    fn apply_snapshot_drops_unreferenced_runs() {
        let mut model = model();
        model.record_event(event_envelope(TerminalRunStatus::Running, 1));
        model.events_by_run.insert("run-gone".into(), Vec::new());
        model
            .events_by_run
            .insert("run-selected".into(), Vec::new());
        model
            .selected_run_by_role
            .insert(AgentRole::TestAgent, "run-selected".into());
        let generation = model.begin_quiet();
        let terminals = model.snapshot.clone().unwrap();
        assert!(model.apply_snapshot(
            generation,
            AgentsDashboardSnapshot {
                terminals,
                fallbacks: vec![],
                free_form_bindings: vec![],
                api_executions: HashMap::new(),
                quota_deltas: Default::default(),
                live_activity: Vec::new(),
                pipelines: Default::default(),
                verifiers: Default::default(),
            }
        ));
        assert!(!model.events_by_run.contains_key("run-gone"));
        assert!(model.events_by_run.contains_key("run-1"));
        assert!(model.events_by_run.contains_key("run-selected"));
    }

    #[test]
    fn a_reread_range_merges_in_order_without_duplicates() {
        let mut model = model();
        assert!(
            model
                .record_event(event_envelope(TerminalRunStatus::Running, 1))
                .is_none()
        );
        let gap = model
            .record_event(event_envelope(TerminalRunStatus::Running, 4))
            .expect("events 2 and 3 are missing");
        assert_eq!((gap.after, gap.before), (1, 4));
        let missing = (2..=4)
            .map(|sequence| event_envelope(TerminalRunStatus::Running, sequence).event)
            .collect();
        model.merge_events("run-1", missing);
        let sequences: Vec<u64> = model.events_by_run["run-1"]
            .iter()
            .map(|event| event.sequence)
            .collect();
        assert_eq!(sequences, vec![1, 2, 3, 4]);
    }

    /// ADR-040 M5 and M6: the persisted actions take the provisional ones' place,
    /// and an ended run leaves its last counters for its header.
    #[test]
    fn persisted_actions_and_the_end_reconcile_the_live_run() {
        use ikore_core::terminals::{
            ActivityCounters, ActivityPhase, AgentActivityPulseV1, EventDetailV1, PulseActionDelta,
            ToolKind,
        };
        let mut model = model();
        let pulse = AgentActivityPulseV1 {
            protocol_version: 1,
            project_id: "project-1".into(),
            run_id: "run-1".into(),
            agent_role: Some(AgentRole::BackendAgent),
            slot_id: None,
            pulse_sequence: 1,
            emitted_at: "2026-11-16T10:00:00.000Z".into(),
            phase: ActivityPhase::RunningTool,
            phase_since_ms: 0,
            last_activity_ms_ago: 0,
            actions: vec![PulseActionDelta::Started {
                ordinal: 1,
                kind: ToolKind::Read,
                name: "Read".into(),
                target: None,
            }],
            actions_dropped: 0,
            counters: ActivityCounters {
                reasoning_blocks: 2,
                reasoning_tokens: Some(830),
                ..ActivityCounters::default()
            },
        };
        assert!(model.live.record(&pulse, std::time::Instant::now()));
        model.record_event(event_envelope(TerminalRunStatus::Running, 1));
        assert_eq!(model.live.get("run-1").unwrap().provisional().len(), 1);
        let mut action = event_envelope(TerminalRunStatus::Running, 2);
        action.event.kind = TerminalEventKind::ToolUse;
        action.event.detail = Some(EventDetailV1::ActionCall {
            v: 1,
            ordinal: 1,
            kind: ToolKind::Read,
            name: "Read".into(),
        });
        model.record_event(action);
        assert!(model.live.get("run-1").unwrap().provisional().is_empty());
        model.record_event(event_envelope(TerminalRunStatus::Completed, 3));
        assert!(model.live.get("run-1").is_none());
        let counters = model.live.finished("run-1").unwrap();
        assert_eq!(
            (counters.reasoning_blocks, counters.reasoning_tokens),
            (2, Some(830))
        );
    }

    #[test]
    fn live_terminal_event_buffer_keeps_only_the_latest_five_hundred_events() {
        let mut model = model();
        for sequence in 1..=1_000 {
            assert!(
                model
                    .record_event(event_envelope(TerminalRunStatus::Running, sequence))
                    .is_none()
            );
        }

        let events = &model.events_by_run["run-1"];
        assert_eq!(events.len(), 500);
        assert_eq!(events.first().map(|event| event.sequence), Some(501));
        assert_eq!(events.last().map(|event| event.sequence), Some(1_000));
    }

    #[test]
    fn api_activity_is_project_scoped_redacted_and_bounded() {
        let mut model = model();
        model.viewer_enabled = true;
        for sequence in 1..=1_000 {
            model.record_llm(&LlmEventEnvelope {
                protocol_version: 1,
                execution_id: "execution-1".into(),
                generation_id: "generation-1".into(),
                sequence,
                context: Some(AgentExecutionContext {
                    project_id: "project-1".into(),
                    pulsation_id: Some("pulse-1".into()),
                    job_id: Some("job-1".into()),
                    target: AgentExecutionTarget::canonical(AgentRole::BackendAgent),
                    stage: "backend".into(),
                }),
                event: LlmStreamEvent::RouteStarted {
                    route_id: "Authorization: Bearer fixture-secret-token".into(),
                },
            });
        }

        let activity = &model.api_activity[&AgentIdentifier::Canonical(AgentRole::BackendAgent)];
        assert_eq!(activity.len(), 200);
        assert!(
            activity
                .iter()
                .all(|line| { ikore_core::secret_redactor::contains_redaction_marker(line) })
        );
        assert!(
            activity
                .iter()
                .all(|line| !line.contains("fixture-secret-token"))
        );
    }

    #[test]
    fn batches_token_segments_and_redacts_a_secret_split_between_chunks() {
        let mut model = model();
        model.viewer_enabled = true;
        let context = AgentExecutionContext {
            project_id: "project-1".into(),
            pulsation_id: Some("pulse-1".into()),
            job_id: Some("job-1".into()),
            target: AgentExecutionTarget::canonical(AgentRole::BackendAgent),
            stage: "backend".into(),
        };
        let events = [
            LlmEventEnvelope {
                protocol_version: 2,
                execution_id: "execution-1".into(),
                generation_id: "generation-1".into(),
                sequence: 1,
                context: Some(context.clone()),
                event: LlmStreamEvent::TokenDelta {
                    text: "Authorization: Bearer fixture-".into(),
                },
            },
            LlmEventEnvelope {
                protocol_version: 2,
                execution_id: "execution-1".into(),
                generation_id: "generation-1".into(),
                sequence: 2,
                context: Some(context),
                event: LlmStreamEvent::TokenDelta {
                    text: "secret-token ✓".into(),
                },
            },
        ];

        assert!(!model.record_llm_batch(&events));
        let activity = &model.api_activity[&AgentIdentifier::Canonical(AgentRole::BackendAgent)];
        assert_eq!(activity.len(), 1);
        assert!(ikore_core::secret_redactor::contains_redaction_marker(
            &activity[0]
        ));
        assert!(!activity[0].contains("fixture-secret-token"));
        assert!(!activity[0].contains("secret-token"));
        assert!(activity[0].contains('✓'));
        assert_eq!(model.api_sequences["execution-1"], 2);

        // A v1 replay can split the same secret across separate paint batches.
        // Never append its suffix to a marker produced by an earlier paint.
        let mut legacy = self::model();
        legacy.viewer_enabled = true;
        for mut event in events {
            event.protocol_version = 1;
            assert!(!legacy.record_llm(&event));
        }
        let activity = &legacy.api_activity[&AgentIdentifier::Canonical(AgentRole::BackendAgent)];
        assert_eq!(activity.len(), 1);
        assert!(activity[0].contains("Legacy API output omitted"));
        assert!(!activity[0].contains("fixture-"));
        assert!(!activity[0].contains("secret-token"));
        assert_eq!(legacy.api_sequences["execution-1"], 2);
    }

    #[test]
    fn dock_buffer_in_agents_model_caps_pending_bytes_at_2mb_and_tracks_omitted_lines() {
        let mut model = self::model();
        let chunk_payload = format!("{}\n", "D".repeat(32 * 1024 - 1));
        for seq in 1..=96u64 {
            let mut env = event_envelope(TerminalRunStatus::Running, seq);
            env.event.stream = Some("stdout".into());
            env.event.content = format!("seq-{seq:03}:{chunk_payload}");
            model.record_event(env);
        }
        let dock = model
            .dock_buffers
            .get("run-1")
            .expect("dock buffer populated by record_event");
        assert!(dock.pending_bytes() <= ikore_core::terminals::DOCK_MAX_PENDING_BYTES);
        assert!(dock.peak_pending_bytes() <= ikore_core::terminals::DOCK_MAX_PENDING_BYTES);
        assert!(dock.omitted_lines() > 0);
        assert!(
            dock.omitted_banner()
                .as_deref()
                .is_some_and(|banner| banner.ends_with("lines omitted"))
        );
        let retained_bytes: usize = model.events_by_run["run-1"]
            .iter()
            .map(|ev| ev.content.len())
            .sum();
        assert!(retained_bytes <= ikore_core::terminals::DOCK_MAX_PENDING_BYTES);
    }
}
