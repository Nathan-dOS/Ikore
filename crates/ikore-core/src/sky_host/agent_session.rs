//! Per-invocation Sky transport for a pipeline step. A CLI session may use
//! its MCP bridge, or resume with the host's closed Path C tool results.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ikore_contracts::custom_pipeline::{AgentSkyGrantV1, AgentSkyRole};
use ikore_contracts::exchange::{ExchangeItemV1, ExchangeKind, Producer, ToolProducer};
use ikore_contracts::pipeline_file::AgentPermissionsV1;
use ikore_contracts::stages::PulsationStage;
use ikore_sky::tools::{
    CliTransportCapabilities, CliTransportDecision, ExecutionId, PATH_C_WARNING, ToolErrorCode,
    negotiate_cli_transport_with_bridge,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::llm::LlmRequest;
use crate::persistence_service::{PersistenceService, PersistenceServiceError};
use crate::terminals::{
    AgentExecutionMode, AutomationStepCompletion, CliBackend, CliCompletion, TerminalError,
    TerminalService, sky_mcp::SkyCliTurn,
};

use super::app::{SkyApp, initial_package_prompt, sky_app};

const MAX_PATH_C_ROUNDS: u32 = 16;

#[derive(PartialEq, Eq)]
pub(crate) enum SkyStageTransition {
    Park,
    Publish,
    Discard,
}

pub(crate) fn sky_stage_transition_after_acceptance(
    db: &rusqlite::Connection,
    pulse: &str,
    stage: PulsationStage,
) -> Result<SkyStageTransition, PersistenceServiceError> {
    let (status, active_stage): (String, String) = db.query_row(
        "SELECT status, stage FROM pulsations WHERE id=?1",
        [pulse],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if status == "failed" {
        return Ok(SkyStageTransition::Discard);
    }
    if active_stage != stage.as_db_value() || status == "done" {
        return Ok(SkyStageTransition::Publish);
    }
    Ok(SkyStageTransition::Park)
}

pub(crate) struct AgentSkySession {
    app: Arc<SkyApp>,
    service: PersistenceService,
    project: String,
    root: PathBuf,
    execution: ExecutionId,
    grant: AgentSkyGrantV1,
    feature: Option<ikore_sky::observatory::BootstrapFeatureInput>,
    pulse: Option<String>,
    agent_id: String,
    agent_label: String,
    toolbox_permissions: AgentPermissionsV1,
    /// The execution and agent version mediated writes are attributed to (`N51` rules 2 and 8);
    /// the Sky step key and version "1" when unset.
    writer: Option<(String, String)>,
    /// Source of the definition that granted the commands (`N100`, `F28 3A`).
    definition: Option<crate::toolbox::approval::CommandSource>,
    /// Check files a return round may not write (`N216`, `F28 3B`).
    protected: Option<globset::GlobSet>,
}

struct ToolboxGrantGuard {
    transport: Arc<super::listener::SkyTransportHost>,
    execution: ExecutionId,
}

impl Drop for ToolboxGrantGuard {
    fn drop(&mut self) {
        self.transport.toolbox.clear(&self.execution);
    }
}

fn default_toolbox_identity_from_sky(
    grant: &AgentSkyGrantV1,
) -> (String, String, AgentPermissionsV1) {
    if let Some(role) = grant.stage.as_ref().and_then(|stage| stage.role) {
        return (
            role.as_str().to_ascii_lowercase(),
            role.as_str().to_owned(),
            crate::host::permissions::default_permissions_for_sky_role(role),
        );
    }
    let mut permissions = AgentPermissionsV1::default();
    permissions.read_files.folders.push(".".to_owned());
    ("agent".to_owned(), "Agent".to_owned(), permissions)
}

pub(crate) fn custom_step_key(run_id: &str, index: u32) -> ExecutionId {
    ExecutionId(format!("pipeline:{run_id}:{index}"))
}

pub(crate) fn stage_unit_key(stage_execution: &str, unit: &str) -> ExecutionId {
    ExecutionId(format!("pulsation:{stage_execution}:{unit}"))
}

pub(crate) fn pulsation_grant(stage: PulsationStage) -> AgentSkyGrantV1 {
    let role = match stage {
        PulsationStage::Intake => AgentSkyRole::Intake,
        PulsationStage::Specification => AgentSkyRole::Specification,
        PulsationStage::Contract => AgentSkyRole::Contract,
        PulsationStage::Code => AgentSkyRole::Code,
        PulsationStage::Test => AgentSkyRole::Test,
        PulsationStage::Integrator => AgentSkyRole::Integrator,
    };
    AgentSkyGrantV1::template(role)
}

impl PersistenceService {
    pub(crate) fn has_sky_stage(
        &self,
        db: &rusqlite::Connection,
        job_id: &str,
    ) -> Result<bool, PersistenceServiceError> {
        let app = super::app::existing_sky_app(self.database_path());
        for key in sky_keys_for_job(db, job_id)? {
            if app
                .as_ref()
                .is_some_and(|app| app.transport().tools().states().project_of(&key).is_ok())
                || super::step_state::load_paused_step(db, &key)?.is_some()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Drain the E8 writer before opening the transaction that parks the stage.
    pub(crate) fn flush_sky_stage(&self) {
        if let Some(app) = super::app::existing_sky_app(self.database_path()) {
            app.writer().flush();
        }
    }

    pub(crate) fn close_sky_stage_in_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        job_id: &str,
        pause: bool,
    ) -> Result<(), PersistenceServiceError> {
        self.close_sky_stage_in_tx_with_reason(tx, job_id, pause, None)
    }

    pub(crate) fn close_sky_stage_in_tx_with_reason(
        &self,
        tx: &rusqlite::Transaction<'_>,
        job_id: &str,
        pause: bool,
        pause_reason: Option<&str>,
    ) -> Result<(), PersistenceServiceError> {
        let app = super::app::existing_sky_app(self.database_path());
        for key in sky_keys_for_job(tx, job_id)? {
            match &app {
                Some(app) if pause => {
                    app.pause_step_with_reason(tx, &key, pause_reason)?;
                }
                Some(app) => app.end_pipeline_step(tx, &key)?,
                None if !pause => super::step_state::delete_step_state(tx, &key)?,
                None => {}
            }
        }
        Ok(())
    }

    /// Snapshots any live Sky step(s) belonging to `job_id` into `sky_step_state` alongside
    /// `pause_reason` without ending them, so a crash before parking retains step state (`V86`, `5-Q12`).
    pub(crate) fn snapshot_sky_stage_for_pause_in_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        job_id: &str,
        pause_reason: &str,
    ) -> Result<(), PersistenceServiceError> {
        let Some(app) = super::app::existing_sky_app(self.database_path()) else {
            return Ok(());
        };
        for key in sky_keys_for_job(tx, job_id)? {
            app.snapshot_step_for_pause_with_reason(tx, &key, pause_reason)?;
        }
        Ok(())
    }

    /// Validates the real status transition before publishing outside the SQLite writer
    /// transaction. The caller holds the pulsation completion guard while it does both.
    pub(crate) fn commit_stage_with_sky<T>(
        &self,
        job_id: &str,
        project_id: &str,
        root: &Path,
        apply: impl Fn(
            &rusqlite::Transaction<'_>,
        ) -> Result<(T, SkyStageTransition), PersistenceServiceError>,
    ) -> Result<T, PersistenceServiceError> {
        let mut db = self.connection()?;
        let has_sky = self.has_sky_stage(&db, job_id)?;
        if has_sky {
            self.flush_sky_stage();
        }
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (outcome, transition) = apply(&tx)?;
        if !has_sky {
            tx.commit()?;
            return Ok(outcome);
        }
        if transition == SkyStageTransition::Publish {
            tx.rollback()?;
            self.publish_stage_sky(job_id, project_id, root)?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let (outcome, committed) = apply(&tx)?;
            if committed != transition {
                return Err(PersistenceServiceError::Validation(
                    "The stage changed during Sky publication.".to_owned(),
                ));
            }
            self.close_sky_stage_in_tx(&tx, job_id, false)?;
            tx.commit()?;
            Ok(outcome)
        } else {
            self.close_sky_stage_in_tx(&tx, job_id, transition == SkyStageTransition::Park)?;
            tx.commit()?;
            Ok(outcome)
        }
    }

    pub(crate) fn publish_stage_sky(
        &self,
        job_id: &str,
        project_id: &str,
        root: &Path,
    ) -> Result<(), PersistenceServiceError> {
        let db = self.connection()?;
        let keys = sky_keys_for_job(&db, job_id)?;
        let mut app = super::app::existing_sky_app(self.database_path());
        for key in keys {
            let live = app
                .as_ref()
                .is_some_and(|app| app.transport().tools().states().project_of(&key).is_ok());
            if !live {
                let Some(snapshot) = super::step_state::load_paused_step(&db, &key)? else {
                    continue;
                };
                if snapshot.project_id != project_id {
                    continue;
                }
                let app = app.get_or_insert_with(|| sky_app(self.database_path()));
                if let Err(error) = app.ensure_project(project_id, root) {
                    eprintln!("Sky proposals cannot be published: {}", error.error.message);
                    continue;
                }
                app.transport().tools().states().restore(snapshot);
            }
            let Some(app) = &app else { continue };
            report_stage_publication(&key, app.publish_stage(project_id, root, &key));
            if self.host().paused(&key.0) {
                return Err(PersistenceServiceError::Io(
                    std::io::ErrorKind::StorageFull.into(),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn project_workspace_path(
        &self,
        project_id: &str,
    ) -> Result<PathBuf, PersistenceServiceError> {
        let db = self.connection()?;
        let path: String = db.query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [project_id],
            |row| row.get(0),
        )?;
        Ok(PathBuf::from(path))
    }

    pub(crate) fn prepare_sky_agent_session(
        &self,
        project: &str,
        root: &Path,
        execution: &ExecutionId,
        grant: &AgentSkyGrantV1,
        pulse: Option<&str>,
    ) -> Result<AgentSkySession, TerminalError> {
        let feature = self
            .active_sky_feature(project, pulse)
            .map_err(|error| TerminalError::Process(error.to_string()))?;
        let app = sky_app(self.database_path());
        app.attach_persistence(self.clone());
        // Step 7 of section 9 (`4-Q107`): reconcile active unresolved human-edit incidents
        // before handing the project's Sky session to a pulsation stage or custom pipeline step.
        app.reconcile_active_incidents_before_session(project, root);
        let (agent_id, agent_label, toolbox_permissions) = default_toolbox_identity_from_sky(grant);
        Ok(AgentSkySession {
            app,
            service: self.clone(),
            project: project.to_owned(),
            root: root.to_path_buf(),
            execution: execution.clone(),
            grant: grant.clone(),
            feature,
            pulse: pulse.map(str::to_owned),
            agent_id,
            agent_label,
            toolbox_permissions,
            writer: None,
            definition: None,
            protected: None,
        })
    }
}

fn sky_keys_for_job(
    db: &rusqlite::Connection,
    job_id: &str,
) -> Result<Vec<ExecutionId>, PersistenceServiceError> {
    let mut statement = db.prepare(
        "SELECT e.id, u.id FROM stage_executions e JOIN stage_work_units u ON u.execution_id = e.id
         WHERE e.job_id = ?1 ORDER BY e.id, u.id",
    )?;
    let mut keys = vec![stage_unit_key(job_id, "serial")];
    keys.extend(
        statement
            .query_map([job_id], |row| {
                let execution: String = row.get(0)?;
                let unit: String = row.get(1)?;
                Ok(stage_unit_key(&execution, &unit))
            })?
            .collect::<Result<Vec<_>, _>>()?,
    );
    Ok(keys)
}

pub(crate) fn report_stage_publication(
    execution: &ExecutionId,
    result: Result<
        (
            crate::orchestration::mandate::guard::WriteSource,
            ikore_sky::tools::StagePublicationReport,
        ),
        ikore_sky::tools::ToolErrorEnvelope,
    >,
) {
    match result {
        Ok((_, report)) => {
            for (_, code) in &report.rejected {
                eprintln!(
                    "{}: Sky publication refused a proposed item: {}",
                    execution.0,
                    code.as_str()
                );
            }
        }
        Err(error) => eprintln!(
            "{}: Sky publication did not complete: {}",
            execution.0, error.error.message
        ),
    }
}

pub(crate) trait SkyCliCompletion {
    fn output(&self) -> &str;
    fn session_id(&self) -> Option<&str>;
    fn run_id(&self) -> &str;
}

impl SkyCliCompletion for AutomationStepCompletion {
    fn output(&self) -> &str {
        &self.raw_output
    }
    fn session_id(&self) -> Option<&str> {
        self.native_session_id.as_deref()
    }
    fn run_id(&self) -> &str {
        &self.terminal_run_id
    }
}

impl SkyCliCompletion for CliCompletion {
    fn output(&self) -> &str {
        &self.raw_output
    }
    fn session_id(&self) -> Option<&str> {
        self.native_session_id.as_deref()
    }
    fn run_id(&self) -> &str {
        &self.terminal_run_id
    }
}

fn bridge_binary() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let directory = executable.parent()?;
    let bridge_name = format!("ikore-mcp{}", std::env::consts::EXE_SUFFIX);
    let adjacent = directory.join(&bridge_name);
    if adjacent.is_file() {
        return adjacent.canonicalize().ok();
    }
    if directory.file_name().is_some_and(|name| name == "deps") {
        return directory
            .parent()?
            .join(bridge_name)
            .canonicalize()
            .ok()
            .filter(|path| path.is_file());
    }
    None
}

fn path_c_result_prompt(result: &Value) -> String {
    let item = ExchangeItemV1::new(
        ExchangeKind::ToolResult,
        Producer::Tool(ToolProducer::SkyPathC),
    );
    crate::exchange::render::render_for_model(&item, "Sky tool result", &result.to_string()).text
}

pub(crate) fn unavailable_api_route() {
    eprintln!(
        "transport_unavailable: Sky is disabled because this API route does not support tool calls."
    );
}

/// Appends an optional `Sky — initial feature package` block to a user prompt,
/// matching the layout used by the CLI transport (`4-Q119`).
pub(crate) fn append_initial_package(prompt: &str, package: Option<&str>) -> String {
    match package {
        Some(block) if !block.is_empty() => format!("{prompt}\n\n{block}"),
        _ => prompt.to_owned(),
    }
}

/// Returns a request with the optional `Sky — initial feature package` block
/// appended to `user_prompt` without cloning when absent (`4-Q119`).
pub(crate) fn request_with_initial_package<'a>(
    request: &'a LlmRequest,
    package: Option<&str>,
) -> std::borrow::Cow<'a, LlmRequest> {
    match package {
        Some(block) if !block.is_empty() => {
            let mut updated = request.clone();
            updated.user_prompt = append_initial_package(&request.user_prompt, Some(block));
            std::borrow::Cow::Owned(updated)
        }
        _ => std::borrow::Cow::Borrowed(request),
    }
}

impl AgentSkySession {
    /// Applies the fixed default toolbox permissions for a built-in pulsation stage (`2C`, `N60`).
    pub(crate) fn with_stage_permissions(mut self, stage: PulsationStage) -> Self {
        let label = format!("{stage:?}");
        self.agent_id = stage.as_db_value().to_ascii_lowercase();
        self.agent_label = label;
        self.toolbox_permissions = crate::host::permissions::default_stage_permissions(stage);
        self
    }

    /// Applies explicit agent identity and toolbox permissions (for custom pipelines or overrides).
    pub(crate) fn with_toolbox_permissions(
        mut self,
        agent_id: impl Into<String>,
        agent_label: impl Into<String>,
        permissions: AgentPermissionsV1,
    ) -> Self {
        self.agent_id = agent_id.into();
        self.agent_label = agent_label.into();
        self.toolbox_permissions = permissions;
        self
    }

    /// Attributes mediated writes to a pipeline execution and the agent version it runs
    /// (`N51` rules 2 and 8), instead of this Sky step.
    pub(crate) fn with_writer(mut self, execution: &str, version: &str) -> Self {
        self.writer = Some((execution.to_owned(), version.to_owned()));
        self
    }

    /// The definition whose commands this agent may run: a new command shows the commit that
    /// holds the running revision, never an arbitrary `HEAD` (`N100`).
    pub(crate) fn with_definition(
        mut self,
        definition: Option<crate::toolbox::approval::CommandSource>,
    ) -> Self {
        self.definition = definition;
        self
    }

    /// Refuses writes to the check files of a return round (`N216`).
    pub(crate) fn with_protected(mut self, protected: Option<globset::GlobSet>) -> Self {
        self.protected = protected;
        self
    }

    /// Builds the free `Sky — initial feature package` block without opening a
    /// tool token or debiting query budget (`SS-R17`, `4-Q64`, `4-Q119`).
    ///
    /// Returns `None` when there is no active feature (including multi-feature
    /// batches, `4-Q73`) or when Sky is unavailable (logging a warning instead
    /// of failing the step).
    pub(crate) fn initial_feature_package_prompt(&self) -> Option<String> {
        self.feature.as_ref()?;
        let step = match self.app.prepare_pipeline_context(
            &self.project,
            &self.root,
            &self.execution,
            &self.grant,
            self.feature.as_ref(),
        ) {
            Ok(step) => step,
            Err(error) => {
                eprintln!(
                    "{}: Sky is unavailable: {}",
                    self.execution.0, error.error.message
                );
                return None;
            }
        };
        if step.transport.policy.capabilities.is_empty() {
            return None;
        }
        match self.app.initial_feature_package(&step) {
            Ok(Some(package)) => Some(initial_package_prompt(&package)),
            Ok(None) => None,
            Err(error) => {
                eprintln!(
                    "{}: Sky initial feature package is unavailable: {}",
                    self.execution.0, error.error.message
                );
                None
            }
        }
    }

    pub(crate) async fn run_llm_cli(
        &self,
        terminal: &Arc<TerminalService>,
        request: &LlmRequest,
        cancellation: &CancellationToken,
    ) -> Result<Option<CliCompletion>, TerminalError> {
        self.run_llm_with_session(terminal, request, cancellation, None)
            .await
    }

    pub(crate) async fn run_llm_with_session(
        &self,
        terminal: &Arc<TerminalService>,
        request: &LlmRequest,
        cancellation: &CancellationToken,
        author: Option<&(String, String)>,
    ) -> Result<Option<CliCompletion>, TerminalError> {
        let Some(role) = request.target.agent_role() else {
            return Ok(None);
        };
        let config = terminal
            .repository()
            .get_config(&request.project_id, role)
            .ok();
        let backend = match request.dispatch.unit.as_ref() {
            Some(unit) => unit.frozen_backend.as_deref().and_then(CliBackend::parse),
            None => config
                .as_ref()
                .filter(|config| config.execution_mode == AgentExecutionMode::CliProcess)
                .map(|config| config.backend),
        };
        let Some(backend) = backend else {
            return terminal.execute_llm_request(request, cancellation).await;
        };
        let (version, supports_mcp, native_resume) =
            terminal.automation_sky_transport(backend).await;
        let result = self
            .run_cli(
                CliTransportCapabilities {
                    backend: backend.as_str().to_owned(),
                    adapter_version: version.unwrap_or_default(),
                    supports_mcp,
                    native_resume,
                },
                &request.generation_id.0,
                |mut turn| {
                    if request.dispatch.unit.is_some() && turn.parent_run_id.is_none() {
                        // A composed correction can resume only its own unit. A repairer
                        // and a model reserve start fresh. Path C links subsequent turns.
                        turn.resume_session_id = author.map(|(session, _)| session.clone());
                        turn.parent_run_id = author.map(|(_, parent)| parent.clone());
                    }
                    terminal.execute_llm_sky_turn(request, cancellation, turn)
                },
            )
            .await;
        if let Ok(Some(ref completion)) = result
            && !completion.subagent_runs.is_empty()
        {
            let _ = self.service.record_completion_subagent_runs(
                &self.execution.0,
                Some(&completion.terminal_run_id),
                completion.backend,
                &self.agent_id,
                request.dispatch.allow_cli_subagents,
                &completion.subagent_runs,
            );
        }
        result
    }

    pub(crate) async fn run_cli<C, Call, Fut>(
        &self,
        capabilities: CliTransportCapabilities,
        call_prefix: &str,
        mut call: Call,
    ) -> Result<Option<C>, TerminalError>
    where
        C: SkyCliCompletion,
        Call: FnMut(SkyCliTurn) -> Fut,
        Fut: Future<Output = Result<Option<C>, TerminalError>>,
    {
        let external =
            self.definition.is_some() && !self.toolbox_permissions.external_mcp.is_empty();
        let unavailable = || {
            TerminalError::Process(
                "External MCP requires the authenticated Ikore CLI bridge.".to_string(),
            )
        };
        if external && !capabilities.supports_mcp {
            return Err(unavailable());
        }
        if !capabilities.supports_mcp && !capabilities.native_resume {
            eprintln!(
                "{}: transport_unavailable: {}",
                self.execution.0,
                ikore_sky::tools::TRANSPORT_DISABLED_ALERT
            );
            let context = self.initial_feature_package_prompt();
            return call(SkyCliTurn {
                context,
                ..Default::default()
            })
            .await;
        }
        let mut step = match self.app.prepare_pipeline_context(
            &self.project,
            &self.root,
            &self.execution,
            &self.grant,
            self.feature.as_ref(),
        ) {
            Ok(step) => step,
            Err(error) => {
                eprintln!(
                    "{}: Sky is unavailable: {}",
                    self.execution.0, error.error.message
                );
                if external {
                    return Err(unavailable());
                }
                return call(SkyCliTurn::default()).await;
            }
        };
        // For file pipelines the engine already froze the node's permissions after applying
        // local overrides and the ceiling. Reapplying overrides here would reopen removed tools.
        let effective_permissions = if self.definition.is_some() {
            self.toolbox_permissions.clone()
        } else {
            self.service
                .resolve_effective_agent_permissions(
                    &self.project,
                    &self.agent_id,
                    &self.toolbox_permissions,
                )
                .unwrap_or_else(|_| self.toolbox_permissions.clone())
        };
        let has_toolbox_scope = external
            || !effective_permissions.read_files.folders.is_empty()
            || !effective_permissions.write_files.folders.is_empty()
            || !effective_permissions.run_commands.is_empty();
        if has_toolbox_scope {
            // `listener.rs:82` (`SkyTransportHost::grant_tools`) is the sole reader of
            // `host_context_only`: clearing it when toolbox scope is non-empty enables the
            // read-only toolbox (`read_file`, `git_status`, `git_diff`) on default stages
            // while keeping host-context-only agents (empty toolbox scope) locked out (`G4`).
            step.transport.policy.host_context_only = false;
        }
        let context = &step.transport.context;
        let policy = &step.transport.policy;
        // An agent with host tools and no Sky search still needs the authenticated pipe: the
        // toolbox travels on it (`F28 3A`).
        if policy.capabilities.is_empty() && !has_toolbox_scope {
            return call(SkyCliTurn::default()).await;
        }
        let bridge = bridge_binary();
        let mut decision = negotiate_cli_transport_with_bridge(
            &capabilities,
            policy,
            bridge.is_none(),
            bridge.unwrap_or_default(),
        );
        if external && !matches!(decision, CliTransportDecision::Mcp { .. }) {
            return Err(unavailable());
        }
        if let CliTransportDecision::Disabled { red_alert, .. } = &decision {
            eprintln!("transport_unavailable: {red_alert}");
            let package = match self.app.initial_feature_package(&step) {
                Ok(package) => package.as_ref().map(initial_package_prompt),
                Err(error) => {
                    eprintln!(
                        "{}: Sky initial feature package is unavailable: {}",
                        self.execution.0, error.error.message
                    );
                    None
                }
            };
            return call(SkyCliTurn {
                context: package,
                ..Default::default()
            })
            .await;
        }
        let issued = self
            .app
            .open_pipeline_step(&step, self.pulse.as_deref())
            .map_err(|error| TerminalError::Process(error.error.message))?;
        // Production wiring of `SkyTransportHost::grant_tools` (2C, Lesson 4):
        // install the resolved toolbox grant (`N9` overrides included) for this authenticated
        // execution, and guarantee revocation on every exit path via RAII drop guard.
        // Strictly additive: default native CLI tools are not disabled (`F28-Q32`).
        let toolbox_guard = if has_toolbox_scope {
            let (writer_execution, writer_version) = self
                .writer
                .clone()
                .unwrap_or_else(|| (self.execution.0.clone(), "1".to_owned()));
            let toolbox_grant = crate::toolbox::bridge::Grant::new(
                self.service.clone(),
                &self.project,
                &effective_permissions,
                None,
            )
            .with_protected(self.protected.clone())
            .with_source(self.definition.clone())
            .with_writer(crate::mediated_writes::Actor::agent(
                &writer_execution,
                &self.agent_id,
                &self.agent_label,
                &writer_version,
            ))
            .with_agent(&self.agent_id, &self.agent_label);
            let toolbox_grant = if external {
                toolbox_grant
                    .with_external_servers(&writer_execution, &effective_permissions.external_mcp)
                    .map_err(|msg| TerminalError::Process(msg.into()))?
            } else {
                toolbox_grant
            };
            self.app
                .transport()
                .grant_tools(&issued.plaintext_token, toolbox_grant)
                .then(|| ToolboxGrantGuard {
                    transport: Arc::clone(self.app.transport()),
                    execution: self.execution.clone(),
                })
        } else {
            None
        };
        if external && toolbox_guard.is_none() {
            return Err(unavailable());
        }
        let package = self
            .app
            .initial_feature_package(&step)
            .map_err(|error| TerminalError::Process(error.error.message))?;
        let resume_session_id = self
            .pulse
            .as_deref()
            .and_then(|pulse| self.service.take_stage_resume_session(pulse));
        let mut turn = SkyCliTurn {
            context: package.as_ref().map(initial_package_prompt),
            resume_session_id,
            ..Default::default()
        };
        if let CliTransportDecision::Mcp { bridge_binary, .. } = &decision {
            #[cfg(windows)]
            if let Ok(injection) =
                self.app
                    .sky_mcp_injection(bridge_binary.clone(), &issued, policy)
            {
                turn.injection = Some(injection);
                eprintln!(
                    "Sky MCP transport for {} {}.",
                    capabilities.backend, capabilities.adapter_version
                );
                match call(turn.clone()).await {
                    Err(TerminalError::SkyMcpSetup(_)) => turn.injection = None,
                    result => return result,
                }
            }
            #[cfg(not(windows))]
            let _ = bridge_binary;
            decision =
                negotiate_cli_transport_with_bridge(&capabilities, policy, true, PathBuf::new());
        }
        // No Path C fallback can provide the authenticated toolbox.
        if external {
            return Err(unavailable());
        }
        match decision {
            CliTransportDecision::PathC {
                console_warning,
                injection_failure_warning,
                ..
            } => {
                eprintln!(
                    "Sky Path C transport for {} {}.",
                    capabilities.backend, capabilities.adapter_version
                );
                eprintln!("{console_warning}");
                if let Some(warning) = injection_failure_warning {
                    eprintln!("{warning}");
                }
            }
            CliTransportDecision::Disabled { red_alert, .. } => {
                eprintln!("transport_unavailable: {red_alert}");
                return call(SkyCliTurn {
                    context: turn.context,
                    ..Default::default()
                })
                .await;
            }
            CliTransportDecision::Mcp { .. } => unreachable!("MCP ran or failed setup"),
        }
        let tools = ikore_sky::tools::mcp::tools_for_policy(policy);
        let mut guidance = format!(
            "{PATH_C_WARNING}\nTo use one Sky tool, return a single JSON object with its name as the key. For search, the value is the queries array. For the other tools, the value is the argument object. Return the requested final answer when you are done. Tool schemas and examples: {}",
            serde_json::to_string(&tools).unwrap_or_default(),
        );
        if policy
            .capabilities
            .contains(&ikore_sky::tools::SkyCapability::Search(
                ikore_sky::search::SearchQueryType::Project,
            ))
        {
            guidance.push_str(
                "\nPath C search example: {\"search\":[{\"type\":\"project\",\"query\":\"shipping in the order total\"}]}",
            );
        }
        let first = turn.context.as_deref().unwrap_or_default();
        turn.context = Some(format!("{guidance}\n\n{first}"));
        turn.path_c = true;
        let agent = turn.agent.clone();
        for round in 1..=MAX_PATH_C_ROUNDS {
            let Some(completion) = call(turn).await? else {
                return Ok(None);
            };
            let key = format!("{call_prefix}:{round}");
            // A search embeds with the synchronous provider, which must not run on
            // the async thread (`ollama.rs`).
            let reply = {
                let tools = Arc::clone(self.app.transport().tools());
                let (context, policy) = (context.clone(), policy.clone());
                let output = completion.output().to_owned();
                tokio::task::spawn_blocking(move || {
                    ikore_sky::tools::loops::path_c_reply(&tools, &context, &policy, &output, &key)
                })
                .await
                .map_err(|error| TerminalError::Process(error.to_string()))?
            };
            let Some(reply) = reply else {
                return Ok(Some(completion));
            };
            let session = completion.session_id().ok_or_else(|| {
                TerminalError::Process(ToolErrorCode::TransportUnavailable.message().to_owned())
            })?;
            turn = SkyCliTurn {
                agent: agent.clone(),
                injection: None,
                resume_session_id: Some(session.to_owned()),
                parent_run_id: Some(completion.run_id().to_owned()),
                context: Some(path_c_result_prompt(&reply)),
                path_c: true,
            };
        }
        Err(TerminalError::Process(
            "The Sky tool loop reached its round limit.".to_owned(),
        ))
    }
}

#[cfg(test)]
#[path = "agent_session_path_c_tests.rs"]
mod path_c_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence_service::CreateProjectRequest;

    fn fixture() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        PersistenceService,
        String,
    ) {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Sky automation test".to_owned()),
            })
            .unwrap()
            .project
            .id;
        (data, workspace, service, project)
    }

    #[tokio::test]
    async fn sky_cli_without_mcp_or_resume_runs_without_sky() {
        let (_data, workspace, service, project) = fixture();
        let key = custom_step_key("disabled", 0);
        let session = service
            .prepare_sky_agent_session(
                &project,
                workspace.path(),
                &key,
                &AgentSkyGrantV1::template(AgentSkyRole::Intake),
                None,
            )
            .unwrap();
        let outcome = session
            .run_cli(
                CliTransportCapabilities {
                    backend: "custom".to_owned(),
                    adapter_version: "test".to_owned(),
                    supports_mcp: false,
                    native_resume: false,
                },
                "disable",
                |turn| async move {
                    assert!(turn.context.is_none());
                    assert!(turn.injection.is_none());
                    assert!(turn.resume_session_id.is_none());
                    assert!(!turn.path_c);
                    Ok(Some(AutomationStepCompletion {
                        terminal_run_id: "disabled-run".to_owned(),
                        raw_output: "Final".to_owned(),
                        observed_model: "fake".to_owned(),
                        native_session_id: None,
                    }))
                },
            )
            .await
            .unwrap();
        assert_eq!(outcome.unwrap().raw_output, "Final");
        assert!(
            session
                .app
                .transport()
                .tools()
                .states()
                .project_of(&key)
                .is_err()
        );
    }

    struct CaptureGateway {
        prompts: std::sync::Mutex<Vec<String>>,
    }

    impl CaptureGateway {
        fn new() -> Self {
            Self {
                prompts: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn prompts(&self) -> Vec<String> {
            self.prompts.lock().unwrap().clone()
        }
    }

    impl crate::llm::LlmGateway for CaptureGateway {
        fn execute<'a>(
            &'a self,
            request: &'a LlmRequest,
            _cancellation: &'a CancellationToken,
        ) -> crate::llm::GatewayFuture<'a> {
            Box::pin(async move {
                use crate::llm::*;
                self.prompts
                    .lock()
                    .unwrap()
                    .push(request.user_prompt.clone());
                Ok(LlmResponse {
                    execution_id: request.execution_id.clone(),
                    generation_id: request.generation_id.clone(),
                    route_id: RouteId::new("route-fixture"),
                    connection_id: ConnectionId::new("conn-fixture"),
                    provider_id: ProviderId::new("fixture"),
                    model: "fixture-model".into(),
                    request_payload: serde_json::json!({}),
                    response_payload: serde_json::json!({}),
                    content: "ok".into(),
                    usage: LlmUsage::default(),
                    finish_reason: None,
                    estimated_cost_usd: None,
                })
            })
        }
    }

    /// Seeds a feature Constellation linked to a pulsation, with two Stars where
    /// the first is quarantined in the active Sky generation and the second stays active.
    fn seed_feature_with_active_and_quarantined_star(
        service: &PersistenceService,
        project_id: &str,
        root: &Path,
        pulse_id: &str,
    ) -> (String, String) {
        use ikore_sky::coordinates::CoordinateSpec;
        use ikore_sky::observatory::{
            BootstrapFeatureInput, StarAuthor, StarKind, StarPublishMutation,
            bootstrap_feature_constellation, load_observatory_snapshot, publish_star_mutations,
        };

        let forge = crate::feature_forge::FeatureForgeService::new(service.clone());
        let created = forge
            .create(crate::feature_forge::CreateFeatureRequest {
                project_id: project_id.to_owned(),
                request_id: format!("req-{pulse_id}"),
                title: "Billing Totals".to_owned(),
                idea: "Compute billing totals cleanly in integer cents".to_owned(),
            })
            .unwrap();
        let feature_id = created.id;
        let now = "2026-12-06T00:00:00Z";
        {
            let db = service.connection().unwrap();
            db.execute(
                "INSERT INTO pulsations(
                    id, project_id, feature_name, status, stage, queue_sequence, created_at, updated_at
                 ) VALUES(?1, ?2, 'Billing Totals', 'running', 'Code', 1, ?3, ?3)",
                rusqlite::params![pulse_id, project_id, now],
            )
            .unwrap();
            db.execute(
                "INSERT INTO work_tasks(
                    id, project_id, draft_json, feature_id, feature_revision,
                    active_pulsation_id, created_at, updated_at
                 ) VALUES('task-4q119', ?1, '{}', ?2, 1, ?3, ?4, ?4)",
                rusqlite::params![project_id, feature_id, pulse_id, now],
            )
            .unwrap();
        }
        let feature = BootstrapFeatureInput {
            feature_id: feature_id.clone(),
            source_title: "Billing Totals".to_owned(),
        };
        let bootstrapped = bootstrap_feature_constellation(root, &feature).unwrap();
        let mutations = vec![
            StarPublishMutation {
                star_id: None,
                expected_base: None,
                heading: "Stars".to_owned(),
                kind: StarKind::Behavior,
                text: "Quarantined legacy billing star that must never reach the prompt."
                    .to_owned(),
                primary_coordinate: Some(CoordinateSpec::Pending),
                also: Vec::new(),
                lines: Vec::new(),
                author: StarAuthor::Agent,
                pulse_id: None,
            },
            StarPublishMutation {
                star_id: None,
                expected_base: None,
                heading: "Stars".to_owned(),
                kind: StarKind::Decision,
                text: "Billing totals always store integer cents.".to_owned(),
                primary_coordinate: None,
                also: Vec::new(),
                lines: Vec::new(),
                author: StarAuthor::Agent,
                pulse_id: None,
            },
        ];
        let published =
            publish_star_mutations(root, &bootstrapped.relative_path, &mutations).unwrap();
        assert!(published.conflicts.is_empty(), "{:?}", published.conflicts);
        let snapshot = load_observatory_snapshot(root).unwrap();
        let note = snapshot
            .constellations
            .iter()
            .find(|note| note.id == bootstrapped.id)
            .unwrap();
        let quarantined_id = note.stars[0].id.0.clone();
        let active_id = note.stars[1].id.0.clone();

        let app = sky_app(service.database_path());
        app.ensure_project(project_id, root).unwrap();
        app.reindex_after_human_edit(
            project_id,
            root,
            &format!("observatory/{}", bootstrapped.relative_path),
        )
        .unwrap();
        let binding = app.transport().tools().binding(project_id).unwrap();
        let index_db = rusqlite::Connection::open(&binding.handle().sqlite_path).unwrap();
        index_db
            .execute(
                "UPDATE stars SET state='quarantined' WHERE id=?1 AND to_generation IS NULL",
                [&quarantined_id],
            )
            .unwrap();
        app.transport()
            .tools()
            .publish_generation(project_id, &binding.generation())
            .unwrap();
        (quarantined_id, active_id)
    }

    fn sample_api_request(project_id: &str, pulse_id: Option<&str>) -> LlmRequest {
        use crate::llm::*;
        LlmRequest {
            execution_id: ExecutionId::new("exec-4q119".to_owned()),
            generation_id: GenerationId::new("gen-4q119".to_owned()),
            project_id: project_id.to_owned(),
            pulsation_id: pulse_id.map(str::to_owned),
            job_id: None,
            agent_run_id: None,
            job_chain: "pulsation:4q119".into(),
            target: AgentExecutionTarget::canonical(AgentRole::BackendAgent),
            stage: "Code".into(),
            system_prompt: "System".into(),
            user_prompt: "Implement billing totals.".into(),
            response_format: ResponseFormat::Text,
            max_output_tokens: 1_024,
            temperature: 0.2,
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(30),
            stream: false,
            legacy_provider: "openai".into(),
            legacy_model: "fixture".into(),
            dispatch: DispatchPolicy::default(),
        }
    }

    #[tokio::test]
    async fn api_route_receives_free_initial_feature_package_without_quarantined_stars_or_tool_token()
     {
        let (_data, workspace, service, project) = fixture();
        let pulse_id = "pulse-api-4q119";
        let (quarantined_id, active_id) = seed_feature_with_active_and_quarantined_star(
            &service,
            &project,
            workspace.path(),
            pulse_id,
        );
        let key = stage_unit_key("stage-api-4q119", "serial");
        let session = service
            .prepare_sky_agent_session(
                &project,
                workspace.path(),
                &key,
                &pulsation_grant(PulsationStage::Code),
                Some(pulse_id),
            )
            .unwrap();
        let gateway = CaptureGateway::new();
        let req = sample_api_request(&project, Some(pulse_id));
        crate::agent_runtime::dispatch_llm(
            &gateway,
            None,
            &req,
            &CancellationToken::new(),
            Some(&session),
        )
        .await
        .expect("API dispatch with Sky initial feature package must succeed");

        let prompts = gateway.prompts();
        assert_eq!(prompts.len(), 1);
        assert!(
            prompts[0].contains("Sky — initial feature package"),
            "missing package header: {}",
            prompts[0]
        );
        assert!(
            prompts[0].contains(&active_id),
            "missing active Star ID {active_id}: {}",
            prompts[0]
        );
        assert!(
            !prompts[0].contains(&quarantined_id),
            "quarantined Star ID {quarantined_id} must not appear: {}",
            prompts[0]
        );
        assert!(
            session
                .app
                .transport()
                .tools()
                .states()
                .project_of(&key)
                .is_err(),
            "API route without tools must not open a tool token or step state"
        );

        // Even if a step state already exists, building the initial package never debits budget.
        let step = session
            .app
            .prepare_pipeline_context(
                &project,
                workspace.path(),
                &key,
                &session.grant,
                session.feature.as_ref(),
            )
            .unwrap();
        session
            .app
            .open_pipeline_step(&step, Some(pulse_id))
            .unwrap();
        let before = session
            .app
            .transport()
            .tools()
            .states()
            .budget(&key, step.transport.policy.query_limit)
            .unwrap()
            .used;
        assert!(session.initial_feature_package_prompt().is_some());
        let after = session
            .app
            .transport()
            .tools()
            .states()
            .budget(&key, step.transport.policy.query_limit)
            .unwrap()
            .used;
        assert_eq!(before, after, "initial feature package must remain free");

        // Without an active feature, no package block is appended.
        let no_feature_key = stage_unit_key("stage-no-feature", "serial");
        let no_feature_session = service
            .prepare_sky_agent_session(
                &project,
                workspace.path(),
                &no_feature_key,
                &pulsation_grant(PulsationStage::Code),
                None,
            )
            .unwrap();
        let no_feature_gw = CaptureGateway::new();
        let no_feature_req = sample_api_request(&project, None);
        crate::agent_runtime::dispatch_llm(
            &no_feature_gw,
            None,
            &no_feature_req,
            &CancellationToken::new(),
            Some(&no_feature_session),
        )
        .await
        .unwrap();
        assert!(!no_feature_gw.prompts()[0].contains("Sky — initial feature package"));
    }

    #[tokio::test]
    async fn api_route_continues_without_package_when_sky_is_unavailable() {
        let (_data, workspace, service, project) = fixture();
        let pulse_id = "pulse-unavail-4q119";
        let _ = seed_feature_with_active_and_quarantined_star(
            &service,
            &project,
            workspace.path(),
            pulse_id,
        );
        // Corrupt sky.toml to simulate an unavailable/unsupported Observatory format.
        std::fs::write(
            workspace.path().join("observatory").join("sky.toml"),
            "format_version = 999\n",
        )
        .unwrap();
        let key = stage_unit_key("stage-unavail", "serial");
        let session = service
            .prepare_sky_agent_session(
                &project,
                workspace.path(),
                &key,
                &pulsation_grant(PulsationStage::Code),
                Some(pulse_id),
            )
            .unwrap();
        // Force a fresh SkyApp over the unsupported observatory so ensure_project returns Err.
        let broken = AgentSkySession {
            app: Arc::new(SkyApp::new_with(service.database_path(), None, false)),
            service: session.service.clone(),
            project: session.project.clone(),
            root: session.root.clone(),
            execution: key,
            grant: session.grant.clone(),
            feature: session.feature.clone(),
            pulse: session.pulse.clone(),
            agent_id: session.agent_id.clone(),
            agent_label: session.agent_label.clone(),
            toolbox_permissions: session.toolbox_permissions.clone(),
            writer: None,
            definition: None,
            protected: None,
        };
        let gateway = CaptureGateway::new();
        let req = sample_api_request(&project, Some(pulse_id));
        crate::agent_runtime::dispatch_llm(
            &gateway,
            None,
            &req,
            &CancellationToken::new(),
            Some(&broken),
        )
        .await
        .expect("step must proceed without package when Sky is unavailable");
        assert!(!gateway.prompts()[0].contains("Sky — initial feature package"));
    }

    #[tokio::test]
    async fn cli_without_mcp_or_resume_receives_free_initial_feature_package_without_quarantined_stars()
     {
        let (_data, workspace, service, project) = fixture();
        let pulse_id = "pulse-cli-notransport-4q119";
        let (quarantined_id, active_id) = seed_feature_with_active_and_quarantined_star(
            &service,
            &project,
            workspace.path(),
            pulse_id,
        );
        let key = custom_step_key("no-transport-4q119", 0);
        let session = service
            .prepare_sky_agent_session(
                &project,
                workspace.path(),
                &key,
                &AgentSkyGrantV1::template(AgentSkyRole::Code),
                Some(pulse_id),
            )
            .unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
        let captured_clone = std::sync::Arc::clone(&captured);
        let outcome = session
            .run_cli(
                CliTransportCapabilities {
                    backend: "custom".to_owned(),
                    adapter_version: "test".to_owned(),
                    supports_mcp: false,
                    native_resume: false,
                },
                "no-transport",
                move |turn| {
                    let captured = std::sync::Arc::clone(&captured_clone);
                    async move {
                        assert!(turn.injection.is_none());
                        assert!(turn.resume_session_id.is_none());
                        assert!(!turn.path_c);
                        *captured.lock().unwrap() = turn.context;
                        Ok(Some(AutomationStepCompletion {
                            terminal_run_id: "no-transport-run".to_owned(),
                            raw_output: "Final".to_owned(),
                            observed_model: "fake".to_owned(),
                            native_session_id: None,
                        }))
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(outcome.unwrap().raw_output, "Final");
        let context = captured
            .lock()
            .unwrap()
            .clone()
            .expect("CLI without transport must still receive initial feature package");
        assert!(context.contains("Sky — initial feature package"));
        assert!(context.contains(&active_id));
        assert!(!context.contains(&quarantined_id));
        assert!(
            session
                .app
                .transport()
                .tools()
                .states()
                .project_of(&key)
                .is_err(),
            "CLI without transport must not open a tool token or step state"
        );
    }

    #[tokio::test]
    async fn run_cli_grants_toolbox_tools_with_overrides_and_revokes_on_exit() {
        let (_data, workspace, service, project) = fixture();
        std::fs::create_dir_all(workspace.path().join("observatory")).unwrap();
        let key = custom_step_key("toolbox-wire", 0);
        // Persist a local developer override before starting the run (`N9`).
        service
            .apply_permission_override(
                &crate::host::permissions::PermissionGrantActor::Developer,
                &project,
                "intake",
                crate::host::permissions::PermissionOverrideKind::WriteFolder,
                "docs",
            )
            .unwrap();
        let session = service
            .prepare_sky_agent_session(
                &project,
                workspace.path(),
                &key,
                &pulsation_grant(PulsationStage::Intake),
                None,
            )
            .unwrap()
            .with_stage_permissions(PulsationStage::Intake);
        let transport = Arc::clone(session.app.transport());
        let key_check = key.clone();
        let saw_tools = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let saw_tools_clone = Arc::clone(&saw_tools);
        let outcome = session
            .run_cli(
                CliTransportCapabilities {
                    backend: "claude".to_owned(),
                    adapter_version: "2.1.325".to_owned(),
                    supports_mcp: true,
                    native_resume: true,
                },
                "toolbox-wire",
                move |_turn| {
                    let transport = Arc::clone(&transport);
                    let key_check = key_check.clone();
                    let saw_tools = Arc::clone(&saw_tools_clone);
                    async move {
                        let names: Vec<String> = transport
                            .toolbox
                            .list(&key_check)
                            .into_iter()
                            .filter_map(|v| {
                                v.get("name").and_then(Value::as_str).map(str::to_owned)
                            })
                            .collect();
                        *saw_tools.lock().unwrap() = names;
                        Ok(Some(AutomationStepCompletion {
                            terminal_run_id: "toolbox-wire-run".to_owned(),
                            raw_output: "Final".to_owned(),
                            observed_model: "fake".to_owned(),
                            native_session_id: None,
                        }))
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(outcome.unwrap().raw_output, "Final");
        let observed = saw_tools.lock().unwrap().clone();
        assert!(
            observed.iter().any(|name| name == "read_file"),
            "run_cli must grant read_file via SkyTransportHost::grant_tools, got {observed:?}"
        );
        assert!(
            observed.iter().any(|name| name == "write_file"),
            "persisted WriteFolder override must enable write_file on next execution, got {observed:?}"
        );
        assert!(
            observed.iter().any(|name| name == "git_status"),
            "full-repo read grant must include git_status, got {observed:?}"
        );
        assert!(
            session.app.transport().toolbox.list(&key).is_empty(),
            "RAII guard must revoke toolbox grant when run_cli exits"
        );
    }

    #[tokio::test]
    async fn g4_default_stages_and_learning_never_announce_write_or_command_tools_and_override_applies_next_run()
     {
        let (_data, workspace, service, project) = fixture();
        std::fs::create_dir_all(workspace.path().join("observatory")).unwrap();

        let default_stages = [
            PulsationStage::Intake,
            PulsationStage::Specification,
            PulsationStage::Contract,
            PulsationStage::Code,
            PulsationStage::Test,
            PulsationStage::Integrator,
        ];

        // 1. All 6 default stages: real `run_cli` + real `sky_mcp_injection` must offer ONLY
        //    read-only toolbox tools (`read_file`, `git_status`, `git_diff`) — NEVER `write_file`
        //    or `run_command` (G4, N53, F28-Q32 confirmed by Nathan 2026-12-16).
        for (idx, stage) in default_stages.into_iter().enumerate() {
            let key = custom_step_key(&format!("g4-stage-{idx}"), 0);
            let session = service
                .prepare_sky_agent_session(
                    &project,
                    workspace.path(),
                    &key,
                    &pulsation_grant(stage),
                    None,
                )
                .unwrap()
                .with_stage_permissions(stage);
            let app = Arc::clone(&session.app);
            let transport = Arc::clone(session.app.transport());
            let key_check = key.clone();
            let observed_tools = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
            let observed_clone = Arc::clone(&observed_tools);
            let observed_announced = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
            let announced_clone = Arc::clone(&observed_announced);

            let outcome = session
                .run_cli(
                    CliTransportCapabilities {
                        backend: "claude".to_owned(),
                        adapter_version: "2.1.325".to_owned(),
                        supports_mcp: true,
                        native_resume: true,
                    },
                    "g4-default",
                    move |turn| {
                        let app = Arc::clone(&app);
                        let transport = Arc::clone(&transport);
                        let key_check = key_check.clone();
                        let observed = Arc::clone(&observed_clone);
                        let announced = Arc::clone(&announced_clone);
                        async move {
                            let names: Vec<String> = transport
                                .toolbox
                                .list(&key_check)
                                .into_iter()
                                .filter_map(|v| {
                                    v.get("name").and_then(Value::as_str).map(str::to_owned)
                                })
                                .collect();
                            *observed.lock().unwrap() = names;

                            if let Some(injection) = turn.injection.as_ref() {
                                *announced.lock().unwrap() = injection.announced_tools.clone();
                            }
                            let _ = app;
                            Ok(Some(AutomationStepCompletion {
                                terminal_run_id: format!("g4-run-{idx}"),
                                raw_output: "Final".to_owned(),
                                observed_model: "fake".to_owned(),
                                native_session_id: None,
                            }))
                        }
                    },
                )
                .await
                .unwrap();
            assert_eq!(outcome.unwrap().raw_output, "Final");

            let tools = observed_tools.lock().unwrap().clone();
            assert!(
                tools.iter().any(|t| t == "read_file"),
                "G4 ({stage:?}): default stage must offer read_file (got {tools:?})"
            );
            assert!(
                tools.iter().any(|t| t == "git_status"),
                "G4 ({stage:?}): default stage must offer git_status (got {tools:?})"
            );
            assert!(
                tools.iter().any(|t| t == "git_diff"),
                "G4 ({stage:?}): default stage must offer git_diff (got {tools:?})"
            );
            assert!(
                !tools.iter().any(|t| t == "write_file"),
                "G4 ({stage:?}): default stage MUST NOT offer write_file (got {tools:?})"
            );
            assert!(
                !tools.iter().any(|t| t == "run_command"),
                "G4 ({stage:?}): default stage MUST NOT offer run_command (got {tools:?})"
            );

            let announced = observed_announced.lock().unwrap().clone();
            if !announced.is_empty() {
                assert!(
                    !announced
                        .iter()
                        .any(|t| t == "write_file" || t == "run_command"),
                    "G4 ({stage:?}): real sky_mcp_injection MUST NOT announce write_file/run_command (got {announced:?})"
                );
            }

            #[cfg(windows)]
            {
                // Exercise `sky_mcp_injection` directly for every stage as well (independent of
                // bridge binary presence) and confirm Claude's `--allowedTools` stays read-only.
                let direct_key = custom_step_key(&format!("g4-direct-{idx}"), 0);
                let mut step = session
                    .app
                    .prepare_pipeline_context(
                        &project,
                        workspace.path(),
                        &direct_key,
                        &pulsation_grant(stage),
                        None,
                    )
                    .unwrap();
                step.transport.policy.host_context_only = false;
                let issued = session.app.open_pipeline_step(&step, None).unwrap();
                let perms = crate::host::permissions::default_stage_permissions(stage);
                let grant =
                    crate::toolbox::bridge::Grant::new(service.clone(), &project, &perms, None)
                        .with_writer(crate::mediated_writes::Actor::agent(
                            &direct_key.0,
                            stage.as_db_value(),
                            stage.as_db_value(),
                            "1",
                        ));
                assert!(
                    session
                        .app
                        .transport()
                        .grant_tools(&issued.plaintext_token, grant)
                );
                let injection = session
                    .app
                    .sky_mcp_injection(
                        PathBuf::from("ikore-mcp.exe"),
                        &issued,
                        &step.transport.policy,
                    )
                    .unwrap();
                assert!(
                    injection.announced_tools.iter().any(|t| t == "read_file")
                        && injection.announced_tools.iter().any(|t| t == "git_status")
                        && injection.announced_tools.iter().any(|t| t == "git_diff"),
                    "G4 ({stage:?}): sky_mcp_injection must announce read_file/git_status/git_diff (got {:?})",
                    injection.announced_tools
                );
                assert!(
                    !injection
                        .announced_tools
                        .iter()
                        .any(|t| t == "write_file" || t == "run_command"),
                    "G4 ({stage:?}): sky_mcp_injection MUST NOT announce write_file or run_command (got {:?})",
                    injection.announced_tools
                );
                session.app.transport().toolbox.clear(&direct_key);
            }
        }

        // 2. Learning role must also remain strictly read-only.
        let learning_key = custom_step_key("g4-learning", 0);
        let learning_session = service
            .prepare_sky_agent_session(
                &project,
                workspace.path(),
                &learning_key,
                &AgentSkyGrantV1::template(AgentSkyRole::Learning),
                None,
            )
            .unwrap()
            .with_toolbox_permissions(
                "learning",
                "Learning",
                crate::host::permissions::default_permissions_for_sky_role(AgentSkyRole::Learning),
            );
        let learning_tools = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let lt_clone = Arc::clone(&learning_tools);
        let lt_transport = Arc::clone(learning_session.app.transport());
        let lt_key = learning_key.clone();
        learning_session
            .run_cli(
                CliTransportCapabilities {
                    backend: "claude".to_owned(),
                    adapter_version: "2.1.325".to_owned(),
                    supports_mcp: true,
                    native_resume: true,
                },
                "g4-learning",
                move |_turn| {
                    let lt_transport = Arc::clone(&lt_transport);
                    let lt_key = lt_key.clone();
                    let lt_clone = Arc::clone(&lt_clone);
                    async move {
                        *lt_clone.lock().unwrap() = lt_transport
                            .toolbox
                            .list(&lt_key)
                            .into_iter()
                            .filter_map(|v| {
                                v.get("name").and_then(Value::as_str).map(str::to_owned)
                            })
                            .collect();
                        Ok(Some(AutomationStepCompletion {
                            terminal_run_id: "g4-learning-run".to_owned(),
                            raw_output: "Final".to_owned(),
                            observed_model: "fake".to_owned(),
                            native_session_id: None,
                        }))
                    }
                },
            )
            .await
            .unwrap();
        let ltools = learning_tools.lock().unwrap().clone();
        assert!(ltools.iter().any(|t| t == "read_file"));
        assert!(
            !ltools
                .iter()
                .any(|t| t == "write_file" || t == "run_command")
        );

        // 3. N9: adding a WriteFolder developer override during an active Code execution must NOT
        //    alter the current execution's grant, and MUST make write_file appear on the NEXT run.
        let run1_key = custom_step_key("g4-n9-run1", 0);
        let session1 = service
            .prepare_sky_agent_session(
                &project,
                workspace.path(),
                &run1_key,
                &pulsation_grant(PulsationStage::Code),
                None,
            )
            .unwrap()
            .with_stage_permissions(PulsationStage::Code);
        let run1_tools_after_override = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let r1_clone = Arc::clone(&run1_tools_after_override);
        let r1_transport = Arc::clone(session1.app.transport());
        let r1_key = run1_key.clone();
        let svc_override = service.clone();
        let proj_override = project.clone();
        session1
            .run_cli(
                CliTransportCapabilities {
                    backend: "claude".to_owned(),
                    adapter_version: "2.1.325".to_owned(),
                    supports_mcp: true,
                    native_resume: true,
                },
                "g4-n9-1",
                move |_turn| {
                    let r1_transport = Arc::clone(&r1_transport);
                    let r1_key = r1_key.clone();
                    let r1_clone = Arc::clone(&r1_clone);
                    let svc_override = svc_override.clone();
                    let proj_override = proj_override.clone();
                    async move {
                        svc_override
                            .apply_permission_override(
                                &crate::host::permissions::PermissionGrantActor::Developer,
                                &proj_override,
                                "code",
                                crate::host::permissions::PermissionOverrideKind::WriteFolder,
                                "src",
                            )
                            .unwrap();
                        *r1_clone.lock().unwrap() = r1_transport
                            .toolbox
                            .list(&r1_key)
                            .into_iter()
                            .filter_map(|v| {
                                v.get("name").and_then(Value::as_str).map(str::to_owned)
                            })
                            .collect();
                        Ok(Some(AutomationStepCompletion {
                            terminal_run_id: "g4-n9-run1".to_owned(),
                            raw_output: "Final".to_owned(),
                            observed_model: "fake".to_owned(),
                            native_session_id: None,
                        }))
                    }
                },
            )
            .await
            .unwrap();
        assert!(
            !run1_tools_after_override
                .lock()
                .unwrap()
                .iter()
                .any(|t| t == "write_file"),
            "G4 / N9: developer override added mid-run must NOT mutate the current execution's tools"
        );

        let run2_key = custom_step_key("g4-n9-run2", 0);
        let session2 = service
            .prepare_sky_agent_session(
                &project,
                workspace.path(),
                &run2_key,
                &pulsation_grant(PulsationStage::Code),
                None,
            )
            .unwrap()
            .with_stage_permissions(PulsationStage::Code);
        let run2_tools = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let r2_clone = Arc::clone(&run2_tools);
        let r2_transport = Arc::clone(session2.app.transport());
        let r2_key = run2_key.clone();
        session2
            .run_cli(
                CliTransportCapabilities {
                    backend: "claude".to_owned(),
                    adapter_version: "2.1.325".to_owned(),
                    supports_mcp: true,
                    native_resume: true,
                },
                "g4-n9-2",
                move |_turn| {
                    let r2_transport = Arc::clone(&r2_transport);
                    let r2_key = r2_key.clone();
                    let r2_clone = Arc::clone(&r2_clone);
                    async move {
                        *r2_clone.lock().unwrap() = r2_transport
                            .toolbox
                            .list(&r2_key)
                            .into_iter()
                            .filter_map(|v| {
                                v.get("name").and_then(Value::as_str).map(str::to_owned)
                            })
                            .collect();
                        Ok(Some(AutomationStepCompletion {
                            terminal_run_id: "g4-n9-run2".to_owned(),
                            raw_output: "Final".to_owned(),
                            observed_model: "fake".to_owned(),
                            native_session_id: None,
                        }))
                    }
                },
            )
            .await
            .unwrap();
        assert!(
            run2_tools.lock().unwrap().iter().any(|t| t == "write_file"),
            "G4 / N9: developer WriteFolder override must enable write_file on the NEXT execution"
        );
    }
}
