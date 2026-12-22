//! Feature 25 (M2a): the automation lane, the supervisor's third (E3). It
//! admits pipeline steps through `automation_slots`, never through the main
//! lane's slot (T12): one step per project and `automation.max_concurrent`
//! in the whole app. Its steps run in a `JoinSet` the lane joins before it
//! returns, so no future is ever detached. A module of `persistence_service`.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::custom_pipeline_store::{
    automation_cancellation_key, load_step_runs, max_concurrent, open_next_step,
};
use super::{PersistenceService, PersistenceServiceError, sleep};
use crate::custom_pipelines::prompt::{self, GateNote, PreviousOutput};
use crate::custom_pipelines::{
    AgentStep, CustomPipelineDefinitionV1, HostTool, HostToolStep, PipelineStep, StageVerdictV1,
    StepOutput, StepTransport, Verdict, automation_slot_id, automation_slot_label,
    parse_definition, parse_verdict, stage_verdict_json_schema,
};
use crate::git_tool::{
    CommitPlanV1, GitOperationStatus, PulsationCommitQueueState, RuleViolation,
    execute_commit_for_pulsation, execute_pull_for_project, execute_push_for_project,
};
use crate::llm::{
    AgentExecutionTarget, DispatchPolicy, ExecutionId, GenerationId, LlmErrorKind, LlmGateway,
    LlmRequest, ResponseFormat,
};
use crate::terminals::{
    AUTOMATION_OUTPUT_TOKENS, AutomationStepRequest, CliBackend, ExecutionOrigin, TerminalError,
    ThinkingLevel,
};

const INTERRUPTED: &str = "The app closed while this step ran.";

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// A step the lane admitted: where it is, its place's token and what it runs.
#[derive(Debug, Clone)]
pub(crate) struct AutomationClaim {
    token: String,
    pub(crate) run_id: String,
    pub(super) step_index: u32,
    pub(super) attempt: u32,
    pub(super) project_id: String,
    pipeline_id: String,
    pub(super) pipeline_name: String,
    pub(super) definition: CustomPipelineDefinitionV1,
    step: PipelineStep,
    pub(super) origin: crate::host::policy::JobOrigin,
    pub(super) always_foreground: bool,
}

impl AutomationClaim {
    pub(super) fn slot_owner_id(&self) -> String {
        format!("{}:{}:{}", self.run_id, self.step_index, self.attempt)
    }

    pub(crate) fn sky_key(&self) -> ikore_sky::tools::ExecutionId {
        crate::sky_host::agent_session::custom_step_key(&self.run_id, self.step_index)
    }
}

/// What the step's agent reads, and the workspace its findings cite.
struct StepContext {
    system: String,
    user: String,
    workspace: PathBuf,
}

/// One answer of the step's agent.
struct StepCall {
    raw: String,
    terminal_run_id: Option<String>,
    llm_execution_id: Option<String>,
}

pub(super) enum StepOutcome {
    Text(String),
    Verdict(StageVerdictV1),
}

pub(super) enum StepFailure {
    Cancelled,
    BranchSwitch(String),
    Failed(String),
}

pub(super) struct StepResult {
    pub(super) outcome: Result<StepOutcome, StepFailure>,
    pub(super) terminal_run_id: Option<String>,
    pub(super) llm_execution_id: Option<String>,
    pub(super) git_operation_id: Option<String>,
}

impl StepResult {
    pub(super) fn failed(message: impl Into<String>) -> Self {
        Self {
            outcome: Err(StepFailure::Failed(message.into())),
            terminal_run_id: None,
            llm_execution_id: None,
            git_operation_id: None,
        }
    }

    pub(super) fn cancelled() -> Self {
        Self {
            outcome: Err(StepFailure::Cancelled),
            terminal_run_id: None,
            llm_execution_id: None,
            git_operation_id: None,
        }
    }

    pub(super) fn with_failure(failure: StepFailure) -> Self {
        Self {
            outcome: Err(failure),
            terminal_run_id: None,
            llm_execution_id: None,
            git_operation_id: None,
        }
    }

    fn record(&mut self, call: &StepCall) {
        if call.terminal_run_id.is_some() {
            self.terminal_run_id.clone_from(&call.terminal_run_id);
        }
        if call.llm_execution_id.is_some() {
            self.llm_execution_id.clone_from(&call.llm_execution_id);
        }
    }
}

/// Model text for the screen and the next step (ADR-030).
fn sanitized(text: &str) -> Result<String, String> {
    crate::llm::adapter::sanitize_model_text(text).map_err(|error| error.to_string())
}

/// A path a finding may cite: relative, inside the workspace, and there.
fn workspace_file(workspace: &Path, file: &str) -> Option<String> {
    let relative = file.trim().replace('\\', "/");
    let path = Path::new(&relative);
    let inside = !relative.is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
    (inside && workspace.join(path).exists()).then_some(relative)
}

/// The verdict as the host keeps it: its text sanitized, and a cited path
/// the workspace lacks dropped and marked (contract `stage-verdict-v1`).
pub(crate) fn checked_verdict(
    mut verdict: StageVerdictV1,
    workspace: &Path,
) -> Result<StageVerdictV1, String> {
    verdict.summary = sanitized(&verdict.summary)?;
    for finding in &mut verdict.findings {
        finding.message = sanitized(&finding.message)?;
        finding.suggestion = finding.suggestion.as_deref().map(sanitized).transpose()?;
        if let Some(file) = finding.file.take() {
            match workspace_file(workspace, &file) {
                Some(file) => finding.file = Some(file),
                None => {
                    finding.file_not_found = true;
                    finding.line = None;
                }
            }
        }
    }
    Ok(verdict)
}

impl PersistenceService {
    pub(crate) fn sky_completion_guard(
        &self,
        run_id: &str,
    ) -> std::sync::Arc<std::sync::Mutex<()>> {
        let mut runs = self
            .runtime_control
            .sky_pipeline_finalization
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        runs.retain(|_, lock| lock.strong_count() != 0);
        if let Some(lock) = runs.get(run_id).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = std::sync::Arc::new(std::sync::Mutex::new(()));
        runs.insert(run_id.to_owned(), std::sync::Arc::downgrade(&lock));
        lock
    }

    /// The lane: recovers what a closed app left, then admits steps while
    /// the ceilings allow and waits for one to finish or for a wakeup.
    pub(super) async fn run_automation_lane(&self, shutdown: &CancellationToken) {
        let service = self.clone();
        match tokio::task::spawn_blocking(move || {
            service.recover_automation_lane()?;
            // F28 3A: repository pipelines left running by a closed app, and conversions
            // from the database it left half done (F28-Q41).
            service.recover_pipeline_executions()?;
            service.requeue_running_visualizers()?;
            service.reconcile_legacy_exports()?;
            service.reconcile_pending_forge_on_startup()
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("automation lane recovery: {error}"),
            Err(error) => eprintln!("automation lane recovery: {error}"),
        }
        let mut steps = JoinSet::new();
        // F28 3D: occurrences a closed app left taken but not started.
        let service = self.clone();
        if let Ok(Ok(left_over)) =
            tokio::task::spawn_blocking(move || service.left_over_schedule_occurrences()).await
        {
            for due in left_over {
                let service = self.clone();
                let stop = shutdown.clone();
                // Closing the app never waits on a precheck: the occurrence stays due and is
                // handed back at the next start.
                steps.spawn(async move {
                    tokio::select! {
                        _ = stop.cancelled() => {}
                        _ = service.run_schedule_occurrence(due) => {}
                    }
                });
            }
        }
        // The scheduler looks when the app opens and then every minute (`N125`).
        let mut next_schedule_tick = std::time::Instant::now();
        let mut next_defaults_pass = std::time::Instant::now();
        let charges_in_flight = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        loop {
            // Register BEFORE inspection so a wakeup between the two is not lost.
            let notified = self.runtime_control.wakeup.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if shutdown.is_cancelled() {
                break;
            }
            if !self.host().can_claim() {
                tokio::select! { _=shutdown.cancelled()=>break, _=tokio::time::sleep(Duration::from_millis(250))=>continue }
            }
            // F28 3A: the files of projects with pending events are read again first.
            let service = self.clone();
            match tokio::task::spawn_blocking(move || service.refresh_event_listeners()).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("pipeline definitions: {error}"),
                Err(error) => eprintln!("pipeline definitions: {error}"),
            }
            // M3: events of the Ikore pipeline become runs before admission.
            let service = self.clone();
            match tokio::task::spawn_blocking(move || service.dispatch_pipeline_triggers()).await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => eprintln!("pipeline triggers: {error}"),
                Err(error) => eprintln!("pipeline triggers: {error}"),
            }
            // Feature 27 (Camada C): domain events become runs before admission.
            let service = self.clone();
            match tokio::task::spawn_blocking(move || service.dispatch_domain_triggers()).await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => eprintln!("domain triggers: {error}"),
                Err(error) => eprintln!("domain triggers: {error}"),
            }
            // M4: admit pending stage verifiers before custom pipeline steps.
            loop {
                let service = self.clone();
                match tokio::task::spawn_blocking(move || service.claim_next_verifier_run()).await {
                    Ok(Ok(Some(claim))) => {
                        let service = self.clone();
                        let stop = shutdown.clone();
                        steps.spawn(async move { service.run_verifier_run(claim, stop).await });
                    }
                    Ok(Ok(None)) => break,
                    Ok(Err(error)) => {
                        eprintln!("stage verifiers lane: {error}");
                        break;
                    }
                    Err(error) => {
                        eprintln!("stage verifiers lane: {error}");
                        break;
                    }
                }
            }
            loop {
                let service = self.clone();
                match tokio::task::spawn_blocking(move || service.claim_next_automation_step())
                    .await
                {
                    Ok(Ok(Some(claim))) => {
                        let service = self.clone();
                        let stop = shutdown.clone();
                        steps.spawn(async move { service.run_automation_step(claim, stop).await });
                    }
                    Ok(Ok(None)) => break,
                    Ok(Err(error)) => {
                        eprintln!("automation lane: {error}");
                        break;
                    }
                    Err(error) => {
                        eprintln!("automation lane: {error}");
                        break;
                    }
                }
            }
            if std::time::Instant::now() >= next_schedule_tick {
                next_schedule_tick = std::time::Instant::now() + Duration::from_secs(60);
                let service = self.clone();
                match tokio::task::spawn_blocking(move || service.tick_pipeline_schedules()).await {
                    Ok(Ok(due)) => {
                        for due in due {
                            let service = self.clone();
                            let stop = shutdown.clone();
                            steps.spawn(async move {
                                tokio::select! {
                                    _ = stop.cancelled() => {}
                                    _ = service.run_schedule_occurrence(due) => {}
                                }
                            });
                        }
                    }
                    Ok(Err(error)) => eprintln!("pipeline schedules: {error}"),
                    Err(error) => eprintln!("pipeline schedules: {error}"),
                }
            }
            // F28 3C: long-wait reminders of checkpoints, and their Visualizers, which nothing
            // waits for.
            let service = self.clone();
            match tokio::task::spawn_blocking(move || {
                // A reminder that cannot be written never stops the Visualizers.
                if let Err(error) = service.tick_checkpoint_reminders() {
                    eprintln!("checkpoint reminders: {error}");
                }
                service.claim_checkpoint_visualizer()
            })
            .await
            {
                Ok(Ok(Some(claim))) => {
                    let service = self.clone();
                    steps.spawn(async move { service.run_checkpoint_visualizer(claim).await });
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => eprintln!("pipeline checkpoints: {error}"),
                Err(error) => eprintln!("pipeline checkpoints: {error}"),
            }
            // F28 3D: a stop made inside another transaction reaches the processes here.
            let service = self.clone();
            if let Ok(Err(error)) =
                tokio::task::spawn_blocking(move || service.sweep_stopped_node_processes()).await
            {
                eprintln!("pipeline processes: {error}");
            }
            // F28 3D: joins whose deadline passed call the developer (`N69`).
            let service = self.clone();
            if let Ok(Err(error)) =
                tokio::task::spawn_blocking(move || service.tick_join_deadlines()).await
            {
                eprintln!("pipeline joins: {error}");
            }
            // F28 3D: action nodes the host runs itself, without a CLI slot (`N46`, `N127`).
            loop {
                let service = self.clone();
                match tokio::task::spawn_blocking(move || service.claim_next_action_node()).await {
                    Ok(Ok(Some(claim))) => {
                        let service = self.clone();
                        steps.spawn(async move { service.run_action_node(claim).await });
                    }
                    Ok(Ok(None)) => break,
                    Ok(Err(error)) => {
                        eprintln!("pipeline action nodes: {error}");
                        break;
                    }
                    Err(error) => {
                        eprintln!("pipeline action nodes: {error}");
                        break;
                    }
                }
            }
            // F28 3E: every few seconds, the defaults that stopped half-way move on, and the
            // Star repair rounds that may start now start (Sky queues the Stars in its own
            // transaction, without a wakeup).
            if std::time::Instant::now() >= next_defaults_pass {
                next_defaults_pass = std::time::Instant::now() + Duration::from_secs(5);
                let service = self.clone();
                if let Ok(Err(error)) =
                    tokio::task::spawn_blocking(move || service.kick_star_repairs()).await
                {
                    eprintln!("star repair: {error}");
                }
                // F28 3G: the charge of the whole project, one step between batches, off the
                // lane: a layer's commit runs the repository's hooks. One pass at a time,
                // panic-safe and joined on lane shutdown.
                if !charges_in_flight.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    struct ClearOnDrop(std::sync::Arc<std::sync::atomic::AtomicBool>);
                    impl Drop for ClearOnDrop {
                        fn drop(&mut self) {
                            self.0.store(false, std::sync::atomic::Ordering::SeqCst);
                        }
                    }
                    let service = self.clone();
                    let guard = ClearOnDrop(charges_in_flight.clone());
                    let handle = tokio::runtime::Handle::current();
                    steps.spawn(async move {
                        let _ = tokio::task::spawn_blocking(move || {
                            let _guard = guard;
                            if let Err(error) = handle.block_on(service.advance_project_charges()) {
                                eprintln!("project charge: {error}");
                            }
                            // The rule engine at each new commit, and the commit of a portrait
                            // made outside a charge (F28 3G cut 3).
                            if let Err(error) = service.architecture_rules_pass() {
                                eprintln!("architecture rules: {error}");
                            }
                            if let Err(error) = handle.block_on(service.commit_portrait_updates()) {
                                eprintln!("architecture portrait: {error}");
                            }
                        })
                        .await;
                    });
                }
            }
            // F28 3A: ready agents of repository pipelines, through unified admission.
            loop {
                let service = self.clone();
                match tokio::task::spawn_blocking(move || service.claim_next_pipeline_node()).await
                {
                    Ok(Ok(Some(claim))) => {
                        let service = self.clone();
                        let stop = shutdown.clone();
                        steps.spawn(async move { service.run_pipeline_node(claim, stop).await });
                    }
                    Ok(Ok(None)) => break,
                    Ok(Err(error)) => {
                        eprintln!("pipeline files lane: {error}");
                        break;
                    }
                    Err(error) => {
                        eprintln!("pipeline files lane: {error}");
                        break;
                    }
                }
            }
            tokio::select! {
                _ = shutdown.cancelled() => break,
                Some(_) = steps.join_next(), if !steps.is_empty() => {}
                _ = &mut notified => {}
                _ = sleep(Duration::from_secs(1)) => {}
            }
        }
        // Each step sees the shutdown, stops its process and records itself.
        while steps.join_next().await.is_some() {}
    }

    /// A closed app left no process: its places are free again, a running
    /// step is `interrupted` and its run offers `Resume`.
    pub(crate) fn recover_automation_lane(&self) -> Result<(), PersistenceServiceError> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now();
        tx.execute("DELETE FROM automation_slots", [])?;
        // 5-Q12 (1): recover any running custom pipeline runs that had a durable `base_changed`
        // pause request persisted before a crash as `base_changed` interruptions with paused Sky
        // step state rather than ordinary app-close interruptions (`V86`, `FD2`).
        let sky = crate::sky_host::app::existing_sky_app(self.database_path());
        for (run_id, _reason, diagnostic) in
            crate::sky_host::step_state::load_all_pending_base_changed_pauses(
                &tx,
                crate::sky_host::step_state::BASE_CHANGED_TARGET_PIPELINE_RUN,
            )?
        {
            let run_status: Option<String> = tx
                .query_row(
                    "SELECT status FROM custom_pipeline_runs WHERE id = ?1",
                    [&run_id],
                    |row| row.get(0),
                )
                .optional()?;
            if run_status.as_deref() == Some("running") {
                let running_steps: Vec<(u32, u32)> = {
                    let mut stmt = tx.prepare(
                        "SELECT step_index, attempt FROM custom_pipeline_step_runs
                          WHERE run_id = ?1 AND status = 'running'",
                    )?;
                    stmt.query_map([&run_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<Result<Vec<_>, _>>()?
                };
                for (step_index, attempt) in running_steps {
                    if let Some(app) = &sky {
                        let sky_key =
                            crate::sky_host::agent_session::custom_step_key(&run_id, step_index);
                        app.pause_step_with_reason(&tx, &sky_key, Some("base_changed"))?;
                    }
                    tx.execute(
                        "UPDATE custom_pipeline_step_runs
                            SET status='interrupted', error=?4, finished_at=?5
                          WHERE run_id=?1 AND step_index=?2 AND attempt=?3 AND status='running'",
                        params![run_id, step_index, attempt, diagnostic, now],
                    )?;
                }
                tx.execute(
                    "UPDATE custom_pipeline_runs
                        SET status='interrupted', error=?2, updated_at=?3, finished_at=NULL
                      WHERE id=?1 AND status='running'",
                    params![run_id, diagnostic, now],
                )?;
            }
            crate::sky_host::step_state::delete_pending_base_changed_pause(
                &tx,
                crate::sky_host::step_state::BASE_CHANGED_TARGET_PIPELINE_RUN,
                &run_id,
            )?;
        }
        tx.execute(
            "UPDATE custom_pipeline_step_runs
                SET status=CASE WHEN (SELECT r.status FROM custom_pipeline_runs r WHERE r.id=run_id)='running'
                                THEN 'interrupted' ELSE 'cancelled' END,
                    error=CASE WHEN (SELECT r.status FROM custom_pipeline_runs r WHERE r.id=run_id)='running'
                               THEN ?2 ELSE error END,
                    finished_at=?1
              WHERE status='running'",
            params![now, INTERRUPTED],
        )?;
        tx.execute(
            "UPDATE custom_pipeline_runs SET status='interrupted',error=?2,updated_at=?1
              WHERE status='running' AND EXISTS(
                SELECT 1 FROM custom_pipeline_step_runs s
                 WHERE s.run_id=custom_pipeline_runs.id
                   AND s.step_index=custom_pipeline_runs.current_step
                   AND s.status='interrupted'
                   AND s.attempt=(SELECT max(t.attempt) FROM custom_pipeline_step_runs t
                                   WHERE t.run_id=s.run_id AND t.step_index=s.step_index))",
            params![now, INTERRUPTED],
        )?;
        Self::recover_stage_verifiers_in_tx(&tx, &now)?;
        tx.commit()?;
        Ok(())
    }

    /// The oldest queued agent step whose project has no step running, when
    /// the app-wide ceiling leaves a place (feature 25, "Faixa de automação").
    pub(crate) fn claim_next_automation_step(
        &self,
    ) -> Result<Option<AutomationClaim>, PersistenceServiceError> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let running: u32 = tx.query_row("SELECT count(*) FROM automation_slots", [], |row| {
            row.get(0)
        })?;
        if running >= max_concurrent(&tx)? {
            return Ok(None);
        }
        struct QueuedStepCandidate {
            run_id: String,
            step_index: u32,
            attempt: u32,
            project_id: String,
            pipeline_id: String,
            pipeline_name: String,
            json: String,
            kind: String,
            step_id: String,
            origin_raw: String,
            always_foreground: bool,
        }
        // 4-Q93: inspect queued candidates in FIFO order and skip writing steps whose project is
        // actively switching branches (leaving them queued without starving read-only steps or
        // other projects).
        let mut candidates: Vec<(usize, QueuedStepCandidate)> = {
            let mut stmt = tx.prepare(
                "SELECT s.run_id,s.step_index,s.attempt,r.project_id,r.pipeline_id,p.name,
                        r.resolved_definition_json,s.kind,s.step_id,
                        COALESCE(r.origin,'developer'),COALESCE(p.always_foreground,0)
                   FROM custom_pipeline_step_runs s
                   JOIN custom_pipeline_runs r ON r.id=s.run_id
                   JOIN custom_pipelines p ON p.id=r.pipeline_id
                  WHERE s.status='queued' AND s.kind IN ('agent','host_tool','canonical')
                    AND r.status IN ('queued','running') AND s.step_index=r.current_step
                    AND NOT EXISTS(SELECT 1 FROM automation_slots a
                                    WHERE a.project_id=r.project_id AND a.class='custom_step')
                  ORDER BY r.created_at,r.id,s.attempt",
            )?;
            stmt.query_map([], |row| {
                Ok(QueuedStepCandidate {
                    run_id: row.get(0)?,
                    step_index: row.get(1)?,
                    attempt: row.get(2)?,
                    project_id: row.get(3)?,
                    pipeline_id: row.get(4)?,
                    pipeline_name: row.get(5)?,
                    json: row.get(6)?,
                    kind: row.get(7)?,
                    step_id: row.get(8)?,
                    origin_raw: row.get(9)?,
                    always_foreground: row.get::<_, i64>(10)? != 0,
                })
            })?
            .enumerate()
            .map(|(idx, item)| item.map(|candidate| (idx, candidate)))
            .collect::<Result<Vec<_>, _>>()?
        };
        let viewing = self.viewing_execution();
        let candidate_policy = |candidate: &QueuedStepCandidate| {
            let mut policy =
                crate::host::policy::resolve_agent_runtime_policy(None, &candidate.step_id);
            policy.always_foreground = candidate.always_foreground;
            policy
        };
        candidates.sort_by_key(|(idx, candidate)| {
            let is_viewing = viewing.as_deref() == Some(candidate.run_id.as_str());
            let origin = crate::host::policy::JobOrigin::parse_db_value(&candidate.origin_raw)
                .unwrap_or(crate::host::policy::JobOrigin::Developer);
            let policy = candidate_policy(candidate);
            let priority =
                crate::host::admission::AdmissionPriority::classify(origin, &policy, is_viewing);
            (priority, *idx)
        });
        let token = Uuid::new_v4().to_string();
        let mut selected = None;
        for (_, candidate) in candidates {
            let writes = crate::sky_host::branch::is_writing_pipeline_step(
                &candidate.kind,
                &candidate.step_id,
                &candidate.json,
            );
            if writes && self.is_project_branch_switch_active(&candidate.project_id) {
                self.record_wait_reason(
                    &candidate.run_id,
                    crate::host::admission::WaitReason::BranchSwitch {
                        project_id: candidate.project_id.clone(),
                    },
                );
                continue;
            }
            let is_viewing = viewing.as_deref() == Some(candidate.run_id.as_str());
            let origin = crate::host::policy::JobOrigin::parse_db_value(&candidate.origin_raw)
                .unwrap_or(crate::host::policy::JobOrigin::Developer);
            let policy = candidate_policy(&candidate);
            let priority =
                crate::host::admission::AdmissionPriority::classify(origin, &policy, is_viewing);
            let backend = Self::resolve_custom_step_cli_backend_in_tx(
                &tx,
                &candidate.project_id,
                &candidate.json,
                candidate.step_index,
            );
            let decision = self.admit_execution_in_tx(
                &tx,
                &candidate.project_id,
                &candidate.run_id,
                priority,
                backend,
            )?;
            if !decision.is_admitted() {
                continue;
            }
            let access = if writes {
                crate::host::disk::Access::Write
            } else {
                crate::host::disk::Access::Read
            };
            if let Some(admission) = self.disk_admission(
                &tx,
                &candidate.project_id,
                &candidate.pipeline_id,
                &candidate.run_id,
                access,
                &token,
            )? {
                selected = Some((candidate, admission));
                break;
            } else {
                let reason = if self.host().paused(&candidate.run_id) {
                    crate::host::admission::WaitReason::DiskVolumePaused {
                        volume: candidate.project_id.clone(),
                    }
                } else {
                    crate::host::admission::WaitReason::DiskSpaceRed {
                        volume: candidate.project_id.clone(),
                    }
                };
                self.record_wait_reason(&candidate.run_id, reason);
            }
        }
        let Some((
            QueuedStepCandidate {
                run_id,
                step_index,
                attempt,
                project_id,
                pipeline_id,
                pipeline_name,
                json,
                origin_raw,
                always_foreground,
                ..
            },
            admission,
        )) = selected
        else {
            tx.commit()?;
            return Ok(None);
        };
        let now = now();
        let definition = parse_definition(&json)
            .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
        let Some(step) = definition.steps.get(step_index as usize).cloned() else {
            // The stored run disagrees with its own definition: end it.
            tx.execute(
                "UPDATE custom_pipeline_step_runs SET status='failed',error=?4,finished_at=?5
                  WHERE run_id=?1 AND step_index=?2 AND attempt=?3",
                params![
                    run_id,
                    step_index,
                    attempt,
                    "The step is missing from the stored definition.",
                    now
                ],
            )?;
            tx.execute(
                "UPDATE custom_pipeline_runs SET status='failed',error=?2,finished_at=?3,updated_at=?3
                  WHERE id=?1",
                params![run_id, "The run's definition has no runnable step here.", now],
            )?;
            tx.commit()?;
            return Ok(None);
        };
        if matches!(step, PipelineStep::Gate(_)) {
            tx.execute(
                "UPDATE custom_pipeline_step_runs SET status='failed',error=?4,finished_at=?5
                  WHERE run_id=?1 AND step_index=?2 AND attempt=?3",
                params![
                    run_id,
                    step_index,
                    attempt,
                    "A gate step cannot be queued for worker execution.",
                    now
                ],
            )?;
            tx.execute(
                "UPDATE custom_pipeline_runs SET status='failed',error=?2,finished_at=?3,updated_at=?3
                  WHERE id=?1",
                params![run_id, "The run's definition has a gate at this step.", now],
            )?;
            tx.commit()?;
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO automation_slots(token,class,project_id,owner_id,acquired_at)
             VALUES(?1,'custom_step',?2,?3,?4)",
            params![
                token,
                project_id,
                format!("{run_id}:{step_index}:{attempt}"),
                now
            ],
        )?;
        tx.execute(
            "UPDATE custom_pipeline_step_runs SET status='running',started_at=?4
              WHERE run_id=?1 AND step_index=?2 AND attempt=?3",
            params![run_id, step_index, attempt, now],
        )?;
        tx.execute(
            "UPDATE custom_pipeline_runs SET status='running',updated_at=?2 WHERE id=?1",
            params![run_id, now],
        )?;
        tx.commit()?;
        admission.committed();
        let origin = crate::host::policy::JobOrigin::parse_db_value(&origin_raw)
            .unwrap_or(crate::host::policy::JobOrigin::Developer);
        Ok(Some(AutomationClaim {
            token,
            run_id,
            step_index,
            attempt,
            project_id,
            pipeline_id,
            pipeline_name,
            definition,
            step,
            origin,
            always_foreground,
        }))
    }

    pub(crate) async fn run_automation_step(
        &self,
        claim: AutomationClaim,
        shutdown: CancellationToken,
    ) {
        let retirement = self.clone();
        let (owner, pipeline, execution) = (
            claim.project_id.clone(),
            claim.pipeline_id.clone(),
            claim.run_id.clone(),
        );
        if let Ok(Err(e)) = tokio::task::spawn_blocking(move || {
            retirement.retire_outputs(&owner, &pipeline, &execution)
        })
        .await
        {
            eprintln!("Deferred temporary file cleanup: {e}");
        }
        let key = automation_cancellation_key(&claim.run_id);
        let token = CancellationToken::new();
        self.register_job_cancellation(&key, token.clone());
        // A `Cancel` or `base_changed` pause that landed between the claim and the registration.
        let service = self.clone();
        let run_id = claim.run_id.clone();
        if self.has_base_changed_pipeline_run(&claim.run_id)
            || matches!(
                tokio::task::spawn_blocking(move || service.automation_run_status(&run_id)).await,
                Ok(Ok(Some(status))) if status != "running"
            )
        {
            token.cancel();
        }
        let result = {
            let work = crate::orchestration::panic_guard::catching_panics(
                self.execute_claimed_step(&claim, &token),
            );
            tokio::pin!(work);
            tokio::select! {
                result = &mut work => result,
                _ = shutdown.cancelled() => {
                    token.cancel();
                    work.await
                }
            }
            .unwrap_or_else(StepResult::failed)
        };
        self.unregister_job_cancellation(&key);
        let stopping = shutdown.is_cancelled();
        let base_changed_error = self.take_base_changed_pipeline_run(&claim.run_id);
        let service = self.clone();
        match tokio::task::spawn_blocking(move || {
            let outcome = service.finish_automation_step(
                &claim,
                result,
                stopping,
                base_changed_error.as_deref(),
            );
            if outcome.as_ref().is_err_and(crate::host::disk::full_failure) {
                service
                    .runtime_control
                    .pending_disk_claims
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(
                        claim.run_id.clone(),
                        super::PendingDiskClaim::Automation(Box::new(claim.clone())),
                    );
                service.pause_data_volume(&claim.project_id, &claim.run_id)?;
                return service.disk_finished(&claim.token);
            }
            service.disk_finished(&claim.token)?;
            outcome
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("automation step not recorded: {error}"),
            Err(error) => eprintln!("automation step not recorded: {error}"),
        }
        self.runtime_control.wakeup.notify_waiters();
    }

    fn automation_run_status(
        &self,
        run_id: &str,
    ) -> Result<Option<String>, PersistenceServiceError> {
        Ok(self
            .connection()?
            .query_row(
                "SELECT status FROM custom_pipeline_runs WHERE id=?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    async fn execute_claimed_step(
        &self,
        claim: &AutomationClaim,
        token: &CancellationToken,
    ) -> StepResult {
        match &claim.step {
            PipelineStep::Agent(agent) => self.execute_agent_step(claim, agent, token).await,
            PipelineStep::HostTool(tool_step) => {
                crate::git_tool::admission::background(
                    self.execute_host_tool_step(claim, tool_step, token),
                )
                .await
            }
            PipelineStep::Canonical(canonical) => {
                self.execute_canonical_step(claim, canonical, token).await
            }
            PipelineStep::Gate(_) => StepResult::failed("Gate steps wait for human approval."),
        }
    }

    async fn execute_agent_step(
        &self,
        claim: &AutomationClaim,
        agent: &AgentStep,
        token: &CancellationToken,
    ) -> StepResult {
        let service = self.clone();
        let owned = claim.clone();
        let agent_owned = agent.clone();
        let context = match tokio::task::spawn_blocking(move || {
            service.automation_step_context(&owned, &agent_owned)
        })
        .await
        {
            Ok(Ok(context)) => context,
            Ok(Err(error)) => return StepResult::failed(error.to_string()),
            Err(error) => return StepResult::failed(error.to_string()),
        };
        let mut result = StepResult {
            outcome: Err(StepFailure::Cancelled),
            terminal_run_id: None,
            llm_execution_id: None,
            git_operation_id: None,
        };
        if token.is_cancelled() {
            return result;
        }
        let first = match self
            .call_step_agent(claim, agent, &context.system, &context.user, 1, token)
            .await
        {
            Ok(call) => call,
            Err(failure) => {
                result.outcome = Err(failure);
                return result;
            }
        };
        result.record(&first);
        result.outcome = match agent.output {
            StepOutput::Text => sanitized(&first.raw)
                .map(StepOutcome::Text)
                .map_err(StepFailure::Failed),
            StepOutput::Verdict => {
                let verdict = match parse_verdict(&first.raw) {
                    Ok(verdict) => Ok(verdict),
                    // One correction, with the answer and what was wrong.
                    Err(problem) => {
                        let user = prompt::correction_prompt(&context.user, &first.raw, &problem);
                        match self
                            .call_step_agent(claim, agent, &context.system, &user, 2, token)
                            .await
                        {
                            Ok(second) => {
                                result.record(&second);
                                parse_verdict(&second.raw).map_err(|problem| {
                                    StepFailure::Failed(format!(
                                        "The verdict was invalid twice: {problem}"
                                    ))
                                })
                            }
                            Err(failure) => Err(failure),
                        }
                    }
                };
                verdict.and_then(|verdict| {
                    checked_verdict(verdict, &context.workspace)
                        .map(StepOutcome::Verdict)
                        .map_err(StepFailure::Failed)
                })
            }
        };
        result
    }

    async fn execute_host_tool_step(
        &self,
        claim: &AutomationClaim,
        tool_step: &HostToolStep,
        token: &CancellationToken,
    ) -> StepResult {
        if token.is_cancelled() {
            return StepResult {
                outcome: Err(StepFailure::Cancelled),
                terminal_run_id: None,
                llm_execution_id: None,
                git_operation_id: None,
            };
        }
        let mut result = StepResult {
            outcome: Err(StepFailure::Failed("Host tool did not run.".into())),
            terminal_run_id: None,
            llm_execution_id: None,
            git_operation_id: None,
        };
        let events = self.git_event_bus();
        match tool_step.tool {
            HostTool::GitCommit => {
                let target_pulsation_id = match self.source_pulsation_for_run(&claim.run_id) {
                    Ok(Some(pid)) => pid,
                    Ok(None) => {
                        result.outcome = Err(StepFailure::Failed(
                            "git.commit requires a source pulsation from a Pulsation done trigger."
                                .into(),
                        ));
                        return result;
                    }
                    Err(error) => return StepResult::failed(error.to_string()),
                };

                // Check if the immediately preceding step is an Agent step proposing a CommitPlanV1.
                let prev_agent_and_text = self.preceding_agent_plan_proposal(claim);
                let mut proposed_plan = prev_agent_and_text
                    .as_ref()
                    .and_then(|(_, _, raw)| parse_optional_commit_plan(raw));

                // EnsureDone queue backfilled & fetch pending entries up through target_pulsation_id (P8).
                let queue = match self.list_pulsation_commit_queue(&claim.project_id) {
                    Ok(q) => q,
                    Err(error) => return StepResult::failed(error.to_string()),
                };
                let target_pos = queue
                    .iter()
                    .position(|entry| entry.pulsation_id == target_pulsation_id);
                let to_commit: Vec<String> = match target_pos {
                    Some(idx) => queue[..=idx]
                        .iter()
                        .filter(|entry| entry.state == PulsationCommitQueueState::Pending)
                        .map(|entry| entry.pulsation_id.clone())
                        .collect(),
                    None => vec![target_pulsation_id.clone()],
                };
                if to_commit.is_empty() {
                    result.outcome = Ok(StepOutcome::Text(format!(
                        "No pending commits remained for pulsation {target_pulsation_id}."
                    )));
                    return result;
                }

                let mut summaries = Vec::with_capacity(to_commit.len());
                for pid in to_commit {
                    let is_target = pid == target_pulsation_id;
                    let ext_plan = if is_target {
                        proposed_plan.as_ref()
                    } else {
                        None
                    };
                    let mut outcome = match execute_commit_for_pulsation(
                        self,
                        self.git_locks(),
                        events.as_ref(),
                        &claim.project_id,
                        &pid,
                        None,
                        ext_plan,
                    )
                    .await
                    {
                        Ok(out) => out,
                        Err(error) => return StepResult::failed(error.to_string()),
                    };

                    // If an agent step proposed a CommitPlanV1 and it failed host validation,
                    // ask that agent for one correction and retry once (08 §Uso por agentes).
                    if is_target
                        && outcome.status == GitOperationStatus::Blocked
                        && !outcome
                            .violations
                            .iter()
                            .any(|v| v.code == "branch_switch_required")
                        && ext_plan.is_some()
                        && let Some((prev_idx, prev_agent, prev_raw)) = prev_agent_and_text.as_ref()
                    {
                        let problem = format_violations(&outcome.violations);
                        let corr_user = format!(
                            "Your CommitPlanV1 was rejected by host rules:\n{problem}\n\nPrevious JSON:\n{prev_raw}\n\nReturn only corrected valid CommitPlanV1 JSON."
                        );
                        let mut corr_claim = claim.clone();
                        corr_claim.step_index = *prev_idx;
                        let mut corr_agent = prev_agent.clone();
                        corr_agent.output = StepOutput::Text;
                        let corr_sys = prompt::system_prompt(&claim.pipeline_name, &corr_agent);
                        if let Ok(call) = self
                            .call_step_agent(
                                &corr_claim,
                                &corr_agent,
                                &corr_sys,
                                &corr_user,
                                2,
                                token,
                            )
                            .await
                        {
                            result.record(&call);
                            if let Some(fixed_plan) = parse_optional_commit_plan(&call.raw) {
                                proposed_plan = Some(fixed_plan);
                                match execute_commit_for_pulsation(
                                    self,
                                    self.git_locks(),
                                    events.as_ref(),
                                    &claim.project_id,
                                    &pid,
                                    None,
                                    proposed_plan.as_ref(),
                                )
                                .await
                                {
                                    Ok(retried) => outcome = retried,
                                    Err(error) => return StepResult::failed(error.to_string()),
                                }
                            }
                        }
                    }

                    result.git_operation_id = Some(outcome.operation_id.clone());
                    if outcome.status == GitOperationStatus::Blocked
                        && let Some(request) = outcome
                            .violations
                            .iter()
                            .find(|v| v.code == "branch_switch_required")
                    {
                        result.outcome = Err(StepFailure::BranchSwitch(format!(
                            "branch_switch_required: {}",
                            request.message
                        )));
                        return result;
                    }
                    if outcome.status != GitOperationStatus::Succeeded {
                        result.outcome = Err(StepFailure::Failed(format!(
                            "Commit for pulsation {pid} {}: {}",
                            outcome.status.as_str(),
                            format_violations(&outcome.violations)
                        )));
                        return result;
                    }
                    if outcome.skipped_already_in_head {
                        summaries.push(format!("{pid}: skipped (already in HEAD)"));
                    } else if let Some(receipt) = outcome.receipt {
                        summaries.push(format!(
                            "{pid}: committed {} commit(s) to {}",
                            receipt.commits.len(),
                            receipt.branch
                        ));
                    } else {
                        summaries.push(format!("{pid}: committed"));
                    }
                }
                result.outcome = Ok(StepOutcome::Text(summaries.join("\n")));
                result
            }
            HostTool::GitPush => {
                match execute_push_for_project(
                    self,
                    self.git_locks(),
                    events.as_ref(),
                    &claim.project_id,
                    None,
                )
                .await
                {
                    Ok(outcome) => {
                        result.git_operation_id = Some(outcome.operation_id);
                        if outcome.status == GitOperationStatus::Succeeded {
                            let summary = outcome
                                .receipt
                                .map(|r| r.summary)
                                .unwrap_or_else(|| "Push succeeded.".to_owned());
                            result.outcome = Ok(StepOutcome::Text(summary));
                        } else {
                            result.outcome =
                                Err(StepFailure::Failed(format_violations(&outcome.violations)));
                        }
                        result
                    }
                    Err(error) => StepResult::failed(error.to_string()),
                }
            }
            HostTool::GitPull => {
                let owner_id = claim.slot_owner_id();
                match execute_pull_for_project(
                    self,
                    self.git_locks(),
                    events.as_ref(),
                    &claim.project_id,
                    Some(&owner_id),
                    None,
                )
                .await
                {
                    Ok(outcome) => {
                        result.git_operation_id = Some(outcome.operation_id);
                        if outcome.status == GitOperationStatus::Succeeded {
                            let summary = outcome
                                .receipt
                                .map(|r| r.summary)
                                .unwrap_or_else(|| "Pull succeeded.".to_owned());
                            result.outcome = Ok(StepOutcome::Text(summary));
                        } else {
                            result.outcome =
                                Err(StepFailure::Failed(format_violations(&outcome.violations)));
                        }
                        result
                    }
                    Err(error) => StepResult::failed(error.to_string()),
                }
            }
        }
    }

    pub(crate) fn source_pulsation_for_run(
        &self,
        run_id: &str,
    ) -> Result<Option<String>, PersistenceServiceError> {
        let db = self.connection()?;
        Ok(db
            .query_row(
                "SELECT source_pulsation_id FROM custom_pipeline_runs WHERE id=?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    fn preceding_agent_plan_proposal(
        &self,
        claim: &AutomationClaim,
    ) -> Option<(u32, AgentStep, String)> {
        let prev_idx = claim.step_index.checked_sub(1)?;
        let PipelineStep::Agent(agent) = claim.definition.steps.get(prev_idx as usize)?.clone()
        else {
            return None;
        };
        let db = self.connection().ok()?;
        let runs = load_step_runs(&db, &claim.run_id).ok()?;
        let raw = runs
            .into_iter()
            .filter(|run| run.step_index == prev_idx)
            .max_by_key(|run| run.attempt)
            .and_then(|run| run.output_text)?;
        parse_optional_commit_plan(&raw)?;
        Some((prev_idx, agent, raw))
    }

    /// The step's prompt: its instructions, the trigger, the last agent
    /// step's output before it and the notes left at the gates since then.
    fn automation_step_context(
        &self,
        claim: &AutomationClaim,
        agent: &AgentStep,
    ) -> Result<StepContext, PersistenceServiceError> {
        let db = self.connection()?;
        let workspace: String = db.query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [&claim.project_id],
            |row| row.get(0),
        )?;
        let runs = load_step_runs(&db, &claim.run_id)?;
        let latest = |index: u32| {
            runs.iter()
                .filter(|run| run.step_index == index)
                .max_by_key(|run| run.attempt)
        };
        let mut previous = None;
        let mut notes = Vec::new();
        for index in (0..claim.step_index).rev() {
            match claim.definition.steps.get(index as usize) {
                Some(PipelineStep::Gate(gate)) => {
                    if let Some(note) = latest(index).and_then(|run| run.gate_feedback.clone()) {
                        notes.push(GateNote {
                            label: gate.label.clone(),
                            note,
                        });
                    }
                }
                Some(PipelineStep::Agent(agent)) => {
                    previous =
                        latest(index).and_then(|run| match (&run.verdict, &run.output_text) {
                            (Some(verdict), _) => {
                                Some(PreviousOutput::verdict(&agent.label, verdict))
                            }
                            (None, Some(text)) => Some(PreviousOutput {
                                label: agent.label.clone(),
                                text: text.clone(),
                            }),
                            (None, None) => None,
                        });
                    break;
                }
                Some(PipelineStep::Canonical(canonical)) => {
                    previous = latest(index).and_then(|run| {
                        run.output_text.as_ref().map(|text| PreviousOutput {
                            label: canonical.label.clone(),
                            text: text.clone(),
                        })
                    });
                    break;
                }
                Some(PipelineStep::HostTool(_)) | None => {}
            }
        }
        notes.reverse();
        let (trigger_kind, payload): (String, String) = db.query_row(
            "SELECT trigger_kind,trigger_payload_json FROM custom_pipeline_runs WHERE id=?1",
            [&claim.run_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let trigger = match trigger_kind.as_str() {
            "default_event" => prompt::event_trigger(&payload),
            "domain_event" => prompt::domain_event_trigger(&payload),
            _ => prompt::manual_trigger(),
        };
        Ok(StepContext {
            system: prompt::system_prompt(&claim.pipeline_name, agent),
            user: prompt::user_prompt(agent, &trigger, previous.as_ref(), &notes),
            workspace: PathBuf::from(workspace),
        })
    }

    /// One call of the step's agent, by its CLI or by its API route.
    async fn call_step_agent(
        &self,
        claim: &AutomationClaim,
        agent_step: &AgentStep,
        system: &str,
        user: &str,
        call: u32,
        token: &CancellationToken,
    ) -> Result<StepCall, StepFailure> {
        let agent = &agent_step.agent;
        let slot_id = automation_slot_id(&claim.project_id, &claim.pipeline_id, &agent_step.id);
        let verdict = agent_step.output == StepOutput::Verdict;
        let deadline = Instant::now()
            + ikore_contracts::timeout::AgentTimeoutPolicy::automation().max_timeout();
        match agent.transport {
            StepTransport::Cli => {
                let terminals = self
                    .terminal_service
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
                    .ok_or_else(|| StepFailure::Failed("The CLI runtime is not ready.".into()))?;
                let backend = agent
                    .backend
                    .as_deref()
                    .and_then(CliBackend::parse)
                    .ok_or_else(|| StepFailure::Failed("The step names no known CLI.".into()))?;
                let is_viewing = self.viewing_execution().as_deref() == Some(claim.run_id.as_str());
                let mut policy =
                    crate::host::policy::resolve_agent_runtime_policy(None, &agent_step.id);
                policy.always_foreground = claim.always_foreground;
                let background =
                    crate::host::policy::is_background_work(claim.origin, &policy, is_viewing);
                let request = AutomationStepRequest {
                    project_id: claim.project_id.clone(),
                    slot_id,
                    label: automation_slot_label(&claim.pipeline_name, &agent_step.label),
                    origin: ExecutionOrigin::Automation,
                    pulsation_id: None,
                    backend,
                    model: agent.model.clone(),
                    model_profile: agent.model_profile.clone(),
                    thinking_level: ThinkingLevel::parse(&agent.thinking_level)
                        .unwrap_or(ThinkingLevel::Default),
                    system_prompt: system.to_owned(),
                    user_prompt: user.to_owned(),
                    schema: verdict.then(stage_verdict_json_schema),
                    deadline,
                    background,
                    allow_cli_subagents: false,
                };
                let completion = if let Some(grant) = agent_step.sky.as_deref() {
                    let (version, mcp, resume) = terminals.automation_sky_transport(backend).await;
                    let sky_session = terminals
                        .repository()
                        .project_workspace(&claim.project_id)
                        .map_err(|error| error.to_string())
                        .and_then(|root| {
                            let pulse = self
                                .source_pulsation_for_run(&claim.run_id)
                                .map_err(|error| error.to_string())?;
                            self.prepare_sky_agent_session(
                                &claim.project_id,
                                &root,
                                &claim.sky_key(),
                                grant,
                                pulse.as_deref(),
                            )
                            .map(|session| {
                                // Legacy `AgentStep` carries no repository toolbox declaration (`N60` closed by default);
                                // local permission overrides in `agent_permission_overrides` still apply when present.
                                session.with_toolbox_permissions(
                                    agent_step.id.clone(),
                                    agent_step.label.clone(),
                                    ikore_contracts::pipeline_file::AgentPermissionsV1::default(),
                                )
                            })
                            .map_err(|error| error.to_string())
                        });
                    match sky_session {
                        Ok(sky) => {
                            let capability = ikore_sky::tools::CliTransportCapabilities {
                                backend: backend.as_str().to_owned(),
                                adapter_version: version.unwrap_or_default(),
                                supports_mcp: mcp,
                                native_resume: resume,
                            };
                            let prefix = format!("{}:{call}", claim.slot_owner_id());
                            sky.run_cli(capability, &prefix, |turn| {
                                let request = request.clone();
                                let terminals = &terminals;
                                async move {
                                    terminals
                                        .execute_automation_sky_turn(request, token, turn)
                                        .await
                                        .map(Some)
                                }
                            })
                            .await
                            .and_then(|value| {
                                value.ok_or_else(|| {
                                    TerminalError::Process("No CLI response.".into())
                                })
                            })
                        }
                        Err(error) => {
                            eprintln!("Sky is unavailable for this step: {error}");
                            terminals.execute_automation_step(request, token).await
                        }
                    }
                } else {
                    terminals.execute_automation_step(request, token).await
                }
                .map_err(|error| match error {
                    TerminalError::Cancelled => StepFailure::Cancelled,
                    other => StepFailure::Failed(other.to_string()),
                })?;
                Ok(StepCall {
                    raw: completion.raw_output,
                    terminal_run_id: Some(completion.terminal_run_id),
                    llm_execution_id: None,
                })
            }
            StepTransport::Api => {
                let sky_package = if let Some(grant) = agent_step.sky.as_deref() {
                    crate::sky_host::agent_session::unavailable_api_route();
                    let service = self.clone();
                    let project_id = claim.project_id.clone();
                    let run_id = claim.run_id.clone();
                    let sky_key = claim.sky_key();
                    let grant = grant.clone();
                    tokio::task::spawn_blocking(move || {
                        let root = match service.project_workspace_path(&project_id) {
                            Ok(root) => root,
                            Err(error) => {
                                eprintln!("Sky is unavailable for this step: {error}");
                                return None;
                            }
                        };
                        let pulse = match service.source_pulsation_for_run(&run_id) {
                            Ok(pulse) => pulse,
                            Err(error) => {
                                eprintln!("Sky is unavailable for this step: {error}");
                                return None;
                            }
                        };
                        match service.prepare_sky_agent_session(
                            &project_id,
                            &root,
                            &sky_key,
                            &grant,
                            pulse.as_deref(),
                        ) {
                            Ok(sky) => sky.initial_feature_package_prompt(),
                            Err(error) => {
                                eprintln!("Sky is unavailable for this step: {error}");
                                None
                            }
                        }
                    })
                    .await
                    .ok()
                    .flatten()
                } else {
                    None
                };
                let route_id = agent
                    .api_route_id
                    .clone()
                    .ok_or_else(|| StepFailure::Failed("The step names no API route.".into()))?;
                let service = self.clone();
                let config = tokio::task::spawn_blocking(move || service.load_runtime_config())
                    .await
                    .map_err(|error| StepFailure::Failed(error.to_string()))?
                    .map_err(|error| StepFailure::Failed(error.to_string()))?;
                let execution_id = Uuid::new_v4().to_string();
                let request = LlmRequest {
                    execution_id: ExecutionId::new(execution_id.clone()),
                    generation_id: GenerationId::new(format!(
                        "{}:{}:{}:{call}",
                        claim.run_id, claim.step_index, claim.attempt
                    )),
                    project_id: claim.project_id.clone(),
                    pulsation_id: None,
                    job_id: None,
                    agent_run_id: None,
                    job_chain: format!("pipeline:{}", claim.run_id),
                    target: AgentExecutionTarget::automation(slot_id, route_id),
                    stage: "Automation".into(),
                    system_prompt: system.to_owned(),
                    user_prompt: crate::sky_host::agent_session::append_initial_package(
                        user,
                        sky_package.as_deref(),
                    ),
                    response_format: if verdict {
                        ResponseFormat::JsonSchema {
                            name: "stage_verdict_v1".into(),
                            schema: stage_verdict_json_schema(),
                        }
                    } else {
                        ResponseFormat::Text
                    },
                    max_output_tokens: config.max_output_tokens.min(AUTOMATION_OUTPUT_TOKENS),
                    temperature: config.temperature,
                    deadline,
                    stream: true,
                    legacy_provider: config.provider.as_str().into(),
                    legacy_model: config.model.clone(),
                    dispatch: DispatchPolicy::default(),
                };
                let response = self
                    .llm_router
                    .execute(&request, token)
                    .await
                    .map_err(|error| {
                        if error.kind == LlmErrorKind::Cancelled || token.is_cancelled() {
                            StepFailure::Cancelled
                        } else {
                            StepFailure::Failed(error.to_string())
                        }
                    })?;
                Ok(StepCall {
                    raw: response.content,
                    terminal_run_id: None,
                    llm_execution_id: Some(execution_id),
                })
            }
        }
    }

    /// Records the step, frees its place and moves the run on.
    pub(super) fn finish_automation_step(
        &self,
        claim: &AutomationClaim,
        result: StepResult,
        stopping: bool,
        base_changed_error: Option<&str>,
    ) -> Result<(), PersistenceServiceError> {
        let guard = self.sky_completion_guard(&claim.run_id);
        let _hold = guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let sky = crate::sky_host::app::existing_sky_app(self.database_path());
        let sky_key = claim.sky_key();
        let sky = sky.filter(|app| {
            app.transport()
                .tools()
                .states()
                .project_of(&sky_key)
                .is_ok()
        });
        let successful = matches!(&result.outcome, Ok(StepOutcome::Text(_)))
            || matches!(&result.outcome, Ok(StepOutcome::Verdict(verdict)) if verdict.verdict == Verdict::Pass);
        let run_status = self.automation_run_status(&claim.run_id)?;
        let full = matches!(&result.outcome,Err(StepFailure::Failed(message)) if crate::host::disk::full_message(message));
        if let Some(app) = &sky {
            if successful
                && run_status.as_deref() == Some("running")
                && !self.host().paused(&claim.run_id)
                && let Ok(binding) = app.transport().tools().binding(&claim.project_id)
            {
                crate::sky_host::agent_session::report_stage_publication(
                    &sky_key,
                    app.publish_stage(&claim.project_id, binding.checkout_root(), &sky_key),
                );
            }
            app.writer().flush();
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now();
        tx.execute(
            "DELETE FROM automation_slots WHERE token=?1",
            [&claim.token],
        )?;
        if run_status.as_deref() == Some("running")
            && (full || self.host().paused(&claim.run_id) || self.host().paused(&sky_key.0))
        {
            if !self.host().paused(&claim.run_id) {
                self.pause_volume(
                    &tx,
                    &self.build_root(&claim.project_id)?,
                    &claim.project_id,
                    &claim.run_id,
                )?;
            }
            if let Some(app) = &sky {
                app.pause_step(&tx, &sky_key)?;
            }
            tx.execute("UPDATE custom_pipeline_step_runs SET status='queued',started_at=NULL,finished_at=NULL,error=NULL
              WHERE run_id=?1 AND step_index=?2 AND attempt=?3 AND status='running'",
              params![claim.run_id,claim.step_index,claim.attempt])?;
            tx.execute("UPDATE custom_pipeline_runs SET status='queued',error=NULL,updated_at=?2 WHERE id=?1 AND status='running'",
                params![claim.run_id,now])?;
            tx.commit()?;
            return Ok(());
        }
        let interrupted_reason = base_changed_error.or_else(|| stopping.then_some(INTERRUPTED));
        let interrupted = interrupted_reason.is_some()
            && run_status.as_deref() == Some("running")
            && matches!(&result.outcome, Err(StepFailure::Cancelled));
        if let Some(app) = &sky {
            if interrupted {
                let pause_reason = base_changed_error.map(|_| "base_changed");
                app.pause_step_with_reason(&tx, &sky_key, pause_reason)?;
            } else {
                app.end_pipeline_step(&tx, &sky_key)?;
            }
        }
        tx.execute(
            "UPDATE custom_pipeline_step_runs
                SET terminal_run_id=COALESCE(?4,terminal_run_id),
                    llm_execution_id=COALESCE(?5,llm_execution_id),
                    git_operation_id=COALESCE(?6,git_operation_id),
                    finished_at=?7
              WHERE run_id=?1 AND step_index=?2 AND attempt=?3",
            params![
                claim.run_id,
                claim.step_index,
                claim.attempt,
                result.terminal_run_id,
                result.llm_execution_id,
                result.git_operation_id,
                now
            ],
        )?;
        let set_step = |status: &str,
                        output: Option<&str>,
                        verdict: Option<&str>,
                        error: Option<&str>|
         -> Result<(), PersistenceServiceError> {
            tx.execute(
                "UPDATE custom_pipeline_step_runs SET status=?4,output_text=?5,verdict_json=?6,error=?7
                  WHERE run_id=?1 AND step_index=?2 AND attempt=?3",
                params![claim.run_id, claim.step_index, claim.attempt, status, output, verdict, error],
            )?;
            Ok(())
        };
        let end_run = |status: &str, error: Option<&str>| -> Result<(), PersistenceServiceError> {
            tx.execute(
                "UPDATE custom_pipeline_runs
                    SET status=?2,error=?3,updated_at=?4,
                        finished_at=CASE WHEN ?2='interrupted' THEN NULL ELSE ?4 END
                  WHERE id=?1",
                params![claim.run_id, status, error, now],
            )?;
            Ok(())
        };
        let label = claim.step.label().trim();
        if run_status.as_deref() != Some("running") {
            // Cancelled meanwhile: the run already says so.
            set_step("cancelled", None, None, None)?;
        } else {
            match result.outcome {
                Err(StepFailure::Cancelled) if interrupted_reason.is_some() => {
                    set_step("interrupted", None, None, interrupted_reason)?;
                    end_run("interrupted", interrupted_reason)?;
                }
                Err(StepFailure::Cancelled) => {
                    set_step("cancelled", None, None, None)?;
                    end_run("cancelled", None)?;
                }
                Err(StepFailure::BranchSwitch(message)) => {
                    set_step("interrupted", None, None, Some(&message))?;
                    end_run("interrupted", Some(&message))?;
                }
                Err(StepFailure::Failed(message)) => {
                    set_step("failed", None, None, Some(&message))?;
                    end_run("failed", Some(&format!("{label} failed: {message}")))?;
                }
                Ok(StepOutcome::Text(text)) => {
                    set_step("done", Some(&text), None, None)?;
                    open_next_step(
                        &tx,
                        &claim.run_id,
                        &claim.definition,
                        Some(claim.step_index),
                        &now,
                    )?;
                }
                Ok(StepOutcome::Verdict(verdict)) => {
                    let json = serde_json::to_string(&verdict)
                        .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
                    if verdict.verdict == Verdict::Pass {
                        set_step("passed", None, Some(&json), None)?;
                        open_next_step(
                            &tx,
                            &claim.run_id,
                            &claim.definition,
                            Some(claim.step_index),
                            &now,
                        )?;
                    } else {
                        set_step("rejected", None, Some(&json), None)?;
                        end_run(
                            "failed",
                            Some(&format!("Rejected by {label}: {}", verdict.summary.trim())),
                        )?;
                    }
                }
            }
        }
        tx.commit()?;
        self.clear_execution_admission_state(&claim.run_id);
        Ok(())
    }
}

fn format_violations(violations: &[RuleViolation]) -> String {
    if violations.is_empty() {
        return "Blocked without specific violation details.".to_owned();
    }
    violations
        .iter()
        .map(|v| match &v.path {
            Some(path) => format!("[{}] ({}): {}", v.code, path, v.message),
            None => format!("[{}] {}", v.code, v.message),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn parse_optional_commit_plan(raw: &str) -> Option<CommitPlanV1> {
    let trimmed = raw.trim();
    if let Ok(plan) = serde_json::from_str::<CommitPlanV1>(trimmed) {
        return Some(plan);
    }
    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(str::trim)
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)?;
    serde_json::from_str::<CommitPlanV1>(stripped).ok()
}

#[cfg(test)]
mod tests {
    use ikore_contracts::custom_pipeline::{FindingSeverity, VerdictFinding};

    use super::*;

    #[test]
    fn findings_cite_only_files_inside_the_workspace() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(workspace.path().join("src")).unwrap();
        std::fs::write(workspace.path().join("src/lib.rs"), "").unwrap();
        let finding = |file: &str| VerdictFinding {
            id: file.into(),
            severity: FindingSeverity::Warning,
            message: "m".into(),
            file: Some(file.into()),
            line: Some(3),
            suggestion: None,
            file_not_found: false,
        };
        let verdict = StageVerdictV1 {
            verdict: Verdict::Pass,
            summary: "ok".into(),
            findings: vec![
                finding("src\\lib.rs"),
                finding("../outside.rs"),
                finding("src/missing.rs"),
                finding("C:/Windows/win.ini"),
            ],
        };
        let checked = checked_verdict(verdict, workspace.path()).unwrap();
        assert_eq!(checked.findings[0].file.as_deref(), Some("src/lib.rs"));
        assert_eq!(checked.findings[0].line, Some(3));
        for finding in &checked.findings[1..] {
            assert!(finding.file.is_none() && finding.file_not_found && finding.line.is_none());
        }
    }
}
