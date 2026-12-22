//! Application capabilities supplied to the terminal subsystem.

use crate::{
    repository_context::RepositoryContext,
    sanitization::{SanitizationPolicySnapshot, SanitizationStore},
    secret_redactor::{self, PreparedModelInput, SANITIZATION_POLICY_VERSION},
    usage::{TokenCounts, UsageContext, cli::CliUsageRecorder},
};
use ikore_terminal::{
    host::{
        ContextRedaction, InputProof, PreparedModelInput as OpaqueInput, RedactionResult,
        SnapshotFile, SnapshotPreparation, TerminalHost, TerminalUsageRecorder,
    },
    terminals::{CliBackend, TerminalError, TerminalRun},
};
#[cfg(test)]
use rusqlite::Connection;
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    any::Any,
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug)]
pub(crate) struct CoreTerminalHost;

impl InputProof for PreparedModelInput {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn system_prompt(&self) -> &str {
        self.system_prompt()
    }
    fn user_prompt(&self) -> &str {
        self.user_prompt()
    }
    fn policy_identity(&self) -> &str {
        self.policy_identity()
    }
    fn redaction_count(&self) -> u64 {
        self.redaction_count()
    }
    fn categories(&self) -> &[String] {
        self.categories()
    }
    fn original_bytes(&self) -> usize {
        self.original_bytes()
    }
}

impl TerminalUsageRecorder for CliUsageRecorder {
    fn observe_line(&self, line: &[u8]) -> rusqlite::Result<()> {
        self.observe_line(line)
    }
    fn totals(&self) -> TokenCounts {
        self.totals()
    }
    fn output_tokens_so_far(&self) -> u64 {
        self.output_tokens_so_far()
    }
    fn record_live_partial(&self) -> rusqlite::Result<()> {
        self.record_live_partial()
    }
    fn mark_partial(&self) -> rusqlite::Result<()> {
        self.mark_partial()
    }
}

impl TerminalHost for CoreTerminalHost {
    fn quota_retry_account(
        &self,
        db: &rusqlite::Connection,
        retry: ikore_terminal::host::QuotaRetry<'_>,
    ) -> Option<ikore_terminal::host::ApprovedAccount> {
        use crate::persistence_service::PersistenceService;
        let (Some(from), Some(original), Some(target), Some(model)) = (
            retry.from_backend,
            retry.from_model,
            retry.backend,
            retry.model,
        ) else {
            return None;
        };
        let Ok(Some((mandate, _))) = PersistenceService::current_mandate(db, retry.pulse) else {
            return None;
        };
        if mandate.project_id != retry.project
            || !mandate.transport_for(retry.role).is_some_and(|primary| {
                primary.transport == "cli" && primary.backend.as_deref() == Some(from)
            })
        {
            return None;
        }
        let Ok(current) = crate::host::fallback::approved_reserves_in(
            db,
            retry.project,
            retry.role,
            from,
            original,
        ) else {
            return None;
        };
        let chosen = current.iter().find(|entry| {
            entry.backend == target
                && entry.model == model
                && mandate.capabilities.model_reserves.contains(entry)
        })?;
        let permitted:bool=db.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM stage_work_unit_attempts a
                  JOIN stage_executions e ON e.id=a.execution_id
                  JOIN agent_runs r ON r.id=a.agent_run_id
                  JOIN stage_work_units u ON u.id=a.unit_id AND u.generation=a.unit_generation
                  JOIN stage_invocation_reservations v ON v.id=a.reservation_id
                  JOIN composition_policy_snapshots s ON s.id=a.profile_snapshot_id
                  JOIN agent_fallback_history h ON json_extract(s.snapshot_json,'$.source')='quota_reserve:' || h.id
                  JOIN stage_work_unit_attempts prior ON prior.unit_id=a.unit_id
                    AND prior.unit_generation=a.unit_generation AND prior.ordinal=a.ordinal-1
                  JOIN cli_agent_configs c ON c.project_id=h.project_id AND c.agent_role=h.agent_id
                WHERE h.project_id=?1 AND e.pulsation_id=?2 AND h.execution_id=?2 AND h.agent_id=?3
                  AND a.agent_run_id=?4 AND a.llm_execution_id=?5 AND r.job_id=?6
                  AND h.from_backend=?7 AND h.from_model=?8 AND h.to_backend=?9 AND h.to_model=?10
                  AND h.from_account_id=?11 AND h.to_account_id=?12
                  AND c.execution_mode='cli_process' AND c.backend=h.from_backend AND c.model=h.from_model
                  AND v.pool='extra' AND v.state='started' AND v.llm_execution_id=a.llm_execution_id
                  AND NOT EXISTS(SELECT 1 FROM stage_loop_reservations l WHERE l.reservation_id=v.id)
                  AND prior.state='rejected'
                  AND (prior.executor_kind=a.executor_kind OR
                       ((prior.executor_kind='code_implementer' AND a.executor_kind='code_repairer'
                         OR prior.executor_kind='test_author' AND a.executor_kind='test_repairer')
                        AND EXISTS(SELECT 1 FROM terminal_runs t JOIN pipeline_terminal_accounts p ON p.terminal_run_id=t.id
                            WHERE t.agent_run_id=prior.agent_run_id AND t.parent_run_id IS NOT NULL
                              AND t.backend=h.from_backend AND t.model=h.from_model AND p.account_id=h.from_account_id)))
                  AND prior.error_code IN ('quota_exhausted','quota_limit','account_quota_limit')
                  AND a.state='running' AND u.state='running' AND a.effective_model=h.to_model
                  AND ((a.executor_kind='code_repairer' AND e.stage='Code' AND h.agent_id='backend_agent')
                    OR (a.executor_kind='test_repairer' AND e.stage='Test' AND h.agent_id='test_agent'))
                  AND ((?13 IS NULL AND NOT EXISTS(SELECT 1 FROM terminal_runs t WHERE t.agent_run_id=a.agent_run_id))
                    OR (?13 IS NOT NULL
                        AND EXISTS(SELECT 1 FROM terminal_runs t JOIN pipeline_terminal_accounts p ON p.terminal_run_id=t.id
                            WHERE t.id=?13 AND t.agent_run_id=a.agent_run_id AND t.status='completed'
                              AND t.backend=h.to_backend AND t.model=h.to_model AND p.account_id=h.to_account_id)
                        AND NOT EXISTS(SELECT 1 FROM terminal_runs t
                            WHERE t.agent_run_id=a.agent_run_id AND (t.backend<>h.to_backend OR t.model<>h.to_model)))))",
            params![retry.project,retry.pulse,retry.role,retry.agent_run,retry.llm_execution,retry.job,
                from,original,target,model,chosen.from_account_id,chosen.account_id,retry.parent_run],
            |r|r.get(0)
        ).ok()?;
        if !permitted {
            return None;
        }
        use ikore_terminal::host::ApprovedAccount;
        if chosen.account_id == crate::host::accounts::PRIMARY_ACCOUNT_ID {
            Some(ApprovedAccount::Primary)
        } else {
            let id = uuid::Uuid::parse_str(&chosen.account_id).ok()?;
            let registered: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM cli_accounts WHERE id=?1 AND backend=?2)",
                    params![chosen.account_id, chosen.backend],
                    |r| r.get(0),
                )
                .ok()?;
            registered.then_some(ApprovedAccount::Extra(id))
        }
    }
    fn record_run_status(
        &self,
        transaction: &rusqlite::Connection,
        project_id: &str,
        run_id: &str,
        status: ikore_terminal::terminals::TerminalRunStatus,
    ) -> rusqlite::Result<()> {
        crate::exchange::log::record_terminal_run_status(
            transaction,
            project_id,
            run_id,
            status.as_str(),
        )
        .map(|_| ())
        .map_err(|error| match error {
            crate::exchange::log::ExchangeError::Storage(error) => error,
            other => rusqlite::Error::ToSqlConversionFailure(Box::new(other)),
        })
    }
    fn record_timeline_events(
        &self,
        transaction: &rusqlite::Connection,
        run: &ikore_terminal::host::TimelineRunMetadata,
        events: &[ikore_terminal::terminals::TerminalEvent],
    ) -> rusqlite::Result<()> {
        crate::host::timeline::append_terminal_events_in_tx(transaction, run, events)
    }
    fn open_recording_session(
        &self,
        db_path: &Path,
        run: &TerminalRun,
    ) -> Result<Option<Box<dyn ikore_terminal::host::TerminalRecordingSession>>, String> {
        crate::host::recording::open_live_recording_session(db_path, run)
    }
    fn redact_context(&self, text: &str) -> Result<ContextRedaction, String> {
        secret_redactor::redact_context(text)
    }
    fn redact_secrets(&self, text: &str) -> Result<RedactionResult, String> {
        secret_redactor::redact_secrets(text)
    }
    fn sanitize_model_text_counted(&self, text: &str) -> Result<RedactionResult, String> {
        crate::llm::adapter::sanitize_model_text_counted(text)
            .map_err(|_| "CLI JSON sanitization failed.".to_owned())
    }
    fn prepare_input(
        &self,
        system: &str,
        user: &str,
        candidate: Option<OpaqueInput>,
    ) -> Result<OpaqueInput, TerminalError> {
        let concrete = match candidate.as_ref() {
            Some(candidate) => {
                let proof = candidate
                    .as_any()
                    .downcast_ref::<PreparedModelInput>()
                    .ok_or_else(|| {
                        TerminalError::Redaction("invalid_prepared_input_issuer".into())
                    })?;
                proof
                    .verify_matches(system, user)
                    .map_err(TerminalError::Redaction)?;
                proof.clone()
            }
            None => PreparedModelInput::new(system, user).map_err(TerminalError::Redaction)?,
        };
        // Discard the candidate object: only getters on the validated concrete type are trusted.
        Ok(Arc::new(concrete))
    }
    fn record_prepared_input(
        &self,
        db_path: &Path,
        project: &str,
        pulse: Option<&str>,
        call_id: &str,
        candidate: &OpaqueInput,
    ) -> Result<(), TerminalError> {
        let proof = candidate
            .as_any()
            .downcast_ref::<PreparedModelInput>()
            .ok_or_else(|| TerminalError::Redaction("invalid_prepared_input_issuer".into()))?;
        proof.verify().map_err(TerminalError::Redaction)?;
        SanitizationStore::new(db_path)
            .record_input(
                project,
                pulse,
                call_id,
                proof.policy_identity(),
                proof.redaction_count(),
                proof.categories(),
                proof.original_bytes(),
                0,
            )
            .map_err(TerminalError::Redaction)
    }
    fn prepare_snapshot(
        &self,
        db_path: &Path,
        workspace: &Path,
        run: &TerminalRun,
        max_files: usize,
        max_bytes: u64,
    ) -> Result<SnapshotPreparation, TerminalError> {
        let store = SanitizationStore::new(db_path);
        let policy = store
            .policy_for_project(&run.project_id)
            .map_err(TerminalError::Redaction)?;
        validate_cli_input_policy(db_path, run, &policy)?;
        let context = RepositoryContext::new(workspace)
            .map_err(|error| TerminalError::Security(error.to_string()))?;
        let sources = context
            .safe_snapshot_files(max_files, max_bytes)
            .map_err(|error| TerminalError::Security(error.to_string()))?;
        let mut snapshot = SnapshotPreparation {
            policy_identity: policy.identity().to_owned(),
            files: Vec::with_capacity(sources.len()),
            redaction_count: 0,
            categories: Vec::new(),
            applied_exceptions: Vec::new(),
            original_bytes: 0,
        };
        let mut categories = HashSet::new();
        for source in sources {
            if !secret_redactor::redact_context(&source.relative_path)
                .map_err(TerminalError::Redaction)?
                .spans
                .is_empty()
            {
                return Err(TerminalError::Security(
                    "A snapshot filename contained sensitive content".into(),
                ));
            }
            let projected = store
                .sanitize_source_with_policy(&policy, &source.relative_path, &source.content)
                .map_err(TerminalError::Redaction)?;
            snapshot.original_bytes = snapshot.original_bytes.saturating_add(source.content.len());
            snapshot.redaction_count = snapshot
                .redaction_count
                .saturating_add(projected.spans.len() as u64);
            categories.extend(projected.spans.iter().map(|span| span.category.clone()));
            snapshot
                .applied_exceptions
                .extend(projected.applied_exceptions);
            snapshot.files.push(SnapshotFile {
                relative_path: PathBuf::from(source.relative_path),
                original_sha256: Sha256::digest(source.content.as_bytes()).into(),
                projected_content: projected.text,
            });
        }
        snapshot.categories = categories.into_iter().collect();
        snapshot.categories.sort();
        Ok(snapshot)
    }
    fn record_snapshot(
        &self,
        db_path: &Path,
        run: &TerminalRun,
        snapshot: &SnapshotPreparation,
        duration_ms: u64,
    ) -> Result<(), TerminalError> {
        let store = SanitizationStore::new(db_path);
        let call_id = format!("cli-snapshot:{}", run.id);
        store
            .record_input(
                &run.project_id,
                run.pulsation_id.as_deref(),
                &call_id,
                &snapshot.policy_identity,
                snapshot.redaction_count,
                &snapshot.categories,
                snapshot.original_bytes,
                duration_ms,
            )
            .map_err(TerminalError::Redaction)?;
        store
            .record_exception_uses(&call_id, &snapshot.applied_exceptions)
            .map_err(TerminalError::Redaction)
    }
    fn create_usage_recorder(
        &self,
        db_path: &Path,
        context: UsageContext,
        backend: CliBackend,
    ) -> rusqlite::Result<Arc<dyn TerminalUsageRecorder>> {
        Ok(Arc::new(CliUsageRecorder::new(db_path, context, backend)?))
    }
}

fn validate_cli_input_policy(
    db_path: &Path,
    run: &TerminalRun,
    policy: &SanitizationPolicySnapshot,
) -> Result<(), TerminalError> {
    let receipt: Option<String> = ikore_terminal::history::open(db_path)?.query_row(
        "SELECT policy_identity FROM secret_sanitization_receipts WHERE project_id=?1 AND call_id=?2",
        params![run.project_id, run.llm_execution_id.as_deref().unwrap_or(&run.id)],
        |row| row.get(0),
    ).optional()?;
    match receipt.as_deref() {
        Some(identity)
            if identity == policy.identity() || identity == SANITIZATION_POLICY_VERSION =>
        {
            Ok(())
        }
        _ => Err(TerminalError::Redaction(
            "sanitization_policy_changed_before_cli_launch".into(),
        )),
    }
}

#[cfg(test)]
#[path = "terminals_host_tests.rs"]
mod tests;
