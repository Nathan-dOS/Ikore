//! Per-invocation Sky transport for a pipeline step. A CLI session may use
//! its MCP bridge, or resume with the host's closed Path C tool results.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ikore_contracts::custom_pipeline::{AgentSkyGrantV1, AgentSkyRole};
use ikore_contracts::exchange::{ExchangeItemV1, ExchangeKind, Producer, ToolProducer};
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
    project: String,
    root: PathBuf,
    execution: ExecutionId,
    grant: AgentSkyGrantV1,
    feature: Option<ikore_sky::observatory::BootstrapFeatureInput>,
    pulse: Option<String>,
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
        let app = super::app::existing_sky_app(self.database_path());
        for key in sky_keys_for_job(tx, job_id)? {
            match &app {
                Some(app) if pause => {
                    app.pause_step(tx, &key)?;
                }
                Some(app) => app.end_pipeline_step(tx, &key)?,
                None if !pause => super::step_state::delete_step_state(tx, &key)?,
                None => {}
            }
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
        }
        Ok(())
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
        Ok(AgentSkySession {
            app,
            project: project.to_owned(),
            root: root.to_path_buf(),
            execution: execution.clone(),
            grant: grant.clone(),
            feature,
            pulse: pulse.map(str::to_owned),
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

impl AgentSkySession {
    pub(crate) async fn run_llm_cli(
        &self,
        terminal: &Arc<TerminalService>,
        request: &LlmRequest,
        cancellation: &CancellationToken,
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
        self.run_cli(
            CliTransportCapabilities {
                backend: backend.as_str().to_owned(),
                adapter_version: version.unwrap_or_default(),
                supports_mcp,
                native_resume,
            },
            &request.generation_id.0,
            |turn| terminal.execute_llm_sky_turn(request, cancellation, turn),
        )
        .await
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
        if !capabilities.supports_mcp && !capabilities.native_resume {
            eprintln!(
                "{}: transport_unavailable: {}",
                self.execution.0,
                ikore_sky::tools::TRANSPORT_DISABLED_ALERT
            );
            return call(SkyCliTurn::default()).await;
        }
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
                return call(SkyCliTurn::default()).await;
            }
        };
        let context = &step.transport.context;
        let policy = &step.transport.policy;
        if policy.capabilities.is_empty() {
            return call(SkyCliTurn::default()).await;
        }
        let bridge = bridge_binary();
        let mut decision = negotiate_cli_transport_with_bridge(
            &capabilities,
            policy,
            bridge.is_none(),
            bridge.unwrap_or_default(),
        );
        if let CliTransportDecision::Disabled { red_alert, .. } = &decision {
            eprintln!("transport_unavailable: {red_alert}");
            return call(SkyCliTurn::default()).await;
        }
        let issued = self
            .app
            .open_pipeline_step(&step, self.pulse.as_deref())
            .map_err(|error| TerminalError::Process(error.error.message))?;
        let package = self
            .app
            .initial_feature_package(&step)
            .map_err(|error| TerminalError::Process(error.error.message))?;
        let mut turn = SkyCliTurn {
            context: package.as_ref().map(initial_package_prompt),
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
            let _ = (bridge_binary, issued);
            decision =
                negotiate_cli_transport_with_bridge(&capabilities, policy, true, PathBuf::new());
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
                return call(SkyCliTurn::default()).await;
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
        for round in 1..=MAX_PATH_C_ROUNDS {
            let Some(completion) = call(turn).await? else {
                return Ok(None);
            };
            let key = format!("{call_prefix}:{round}");
            let Some(reply) = ikore_sky::tools::loops::path_c_reply(
                self.app.transport().tools(),
                context,
                policy,
                completion.output(),
                &key,
            ) else {
                return Ok(Some(completion));
            };
            let session = completion.session_id().ok_or_else(|| {
                TerminalError::Process(ToolErrorCode::TransportUnavailable.message().to_owned())
            })?;
            turn = SkyCliTurn {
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
}
