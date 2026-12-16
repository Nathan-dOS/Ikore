//! SQLite admission and executor slots. Ownership survives HITL and process shutdown.
use super::{
    CancellationToken, Connection, Job, JobStatus, OptionalExtension, PersistenceService,
    PersistenceServiceError, PulsationStatus, params,
};
use crate::orchestration::JobClass;
use rusqlite::TransactionBehavior;

pub(super) struct BackgroundClaim {
    pub job: Job,
    pub generation: u64,
    pub cancellation: CancellationToken,
}

#[cfg(test)]
#[path = "coordination_tests.rs"]
mod tests;

pub(super) fn invalid(message: impl Into<String>) -> PersistenceServiceError {
    PersistenceServiceError::Validation(message.into())
}

/// Distinct from `invalid()`: the rejection reads the model's own output, so it
/// is the model's fault rather than the host's, and another sample can fix it.
/// `Validation` is never retried, which is why a report that only had to be
/// rewritten in English used to end the whole Learning run on its first call
/// while two thirds of its budget went unspent.
pub(super) fn model_output_invalid(message: impl Into<String>) -> PersistenceServiceError {
    PersistenceServiceError::ModelOutputInvalid(message.into())
}

pub(super) fn class_name(class: JobClass) -> &'static str {
    match class {
        JobClass::Main => "main",
        JobClass::Background => "background",
    }
}

/// A live executor retains its slot even after its result is committed or user-cancelled.
/// A crash leaves the durable reservation for recovery under the data-directory lock.
pub(super) struct SlotGuard {
    service: PersistenceService,
    token: String,
    notify: bool,
}

pub(super) struct UserCancellationIntent {
    service: PersistenceService,
    pulse: String,
}

impl Drop for UserCancellationIntent {
    fn drop(&mut self) {
        let mut pending = self
            .service
            .runtime_control
            .pending_user_cancels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(count) = pending.get_mut(&self.pulse) {
            *count -= 1;
            if *count == 0 {
                pending.remove(&self.pulse);
            }
        }
        self.service.wake_scheduler();
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        if let Err(error) = self.service.release_runtime_slot(&self.token) {
            eprintln!("executor slot release failed (recovery required): {error}");
        }
        if self.notify {
            self.service.wake_scheduler();
        }
    }
}

impl SlotGuard {
    pub(super) fn quiet(mut self) -> Self {
        self.notify = false;
        self
    }
}

impl PersistenceService {
    pub(super) fn begin_user_cancellation(&self, pulse: &str) -> UserCancellationIntent {
        *self
            .runtime_control
            .pending_user_cancels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(pulse.into())
            .or_default() += 1;
        UserCancellationIntent {
            service: self.clone(),
            pulse: pulse.into(),
        }
    }

    pub(super) fn user_cancellation_pending(&self, pulse: &str) -> bool {
        self.runtime_control
            .pending_user_cancels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(pulse)
    }

    pub(crate) fn wake_scheduler(&self) {
        self.runtime_control.wakeup.notify_waiters();
    }

    pub(super) fn claim_background_id(
        &self,
        id: &str,
    ) -> Result<Option<BackgroundClaim>, PersistenceServiceError> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let job = tx.query_row("SELECT j.id,j.pulsation_id,j.kind,j.status,j.attempts,j.last_error,j.created_at,j.updated_at,j.started_at,j.finished_at,j.cancel_requested_at,j.available_at FROM jobs j WHERE j.id=?1 AND j.job_class='background' AND j.status='pending' AND j.cancellation_reason IS NULL AND (j.available_at IS NULL OR j.available_at<=?2) AND (j.project_id IS NULL OR EXISTS(SELECT 1 FROM projects p WHERE p.id=j.project_id AND p.is_archived=0))",params![id,self.clock.now().to_rfc3339()],Self::map_job).optional()?;
        let Some(mut job) = job else {
            return Ok(None);
        };
        job.attempts += 1;
        let project: Option<String> =
            tx.query_row("SELECT project_id FROM jobs WHERE id=?1", [id], |r| {
                r.get(0)
            })?;
        if project.as_deref().is_some_and(|project_id| {
            crate::sky_host::branch::job_kind_writes_checkout(&job.kind)
                && self.is_project_branch_switch_active(project_id)
        }) {
            if let Some(owner) = project.as_deref() {
                self.record_wait_reason(
                    &job.id,
                    crate::host::admission::WaitReason::BranchSwitch {
                        project_id: owner.to_owned(),
                    },
                );
            }
            return Ok(None);
        }
        if let Some(owner) = project.as_deref() {
            let backend = Self::resolve_job_cli_backend_in_tx(
                &tx,
                owner,
                job.pulsation_id.as_deref(),
                &job.kind,
            );
            let decision = self.admit_execution_in_tx(
                &tx,
                owner,
                &job.id,
                crate::host::admission::AdmissionPriority::Background,
                backend,
            )?;
            if !decision.is_admitted() {
                tx.commit()?;
                return Ok(None);
            }
        }
        let admission = if let Some(owner) = project.as_deref() {
            let access = if crate::sky_host::branch::job_kind_writes_checkout(&job.kind) {
                crate::host::disk::Access::Write
            } else {
                crate::host::disk::Access::Read
            };
            let Some(claim) = self.disk_admission(
                &tx,
                owner,
                &job.kind,
                &job.id,
                access,
                &Self::job_slot_token(&job),
            )?
            else {
                let reason = if self.host().paused(&job.id) {
                    crate::host::admission::WaitReason::DiskVolumePaused {
                        volume: owner.to_owned(),
                    }
                } else {
                    crate::host::admission::WaitReason::DiskSpaceRed {
                        volume: owner.to_owned(),
                    }
                };
                self.record_wait_reason(&job.id, reason);
                tx.commit()?;
                return Ok(None);
            };
            Some(claim)
        } else {
            None
        };
        if !Self::reserve_slot(
            &tx,
            JobClass::Background,
            &Self::job_slot_token(&job),
            project.as_deref(),
            Some(id),
        )? {
            return Ok(None);
        }
        tx.execute("UPDATE jobs SET status='running',generation=generation+1,attempts=attempts+1,started_at=?2,updated_at=?2 WHERE id=?1",params![id,Self::now_iso()])?;
        let generation = tx.query_row("SELECT generation FROM jobs WHERE id=?1", [id], |r| {
            r.get(0)
        })?;
        let cancellation = CancellationToken::new();
        self.register_job_cancellation(id, cancellation.clone());
        if let Err(error) = tx.commit() {
            self.unregister_job_cancellation(id);
            return Err(error.into());
        }
        if let Some(claim) = admission {
            claim.committed();
        }
        job.status = JobStatus::Running;
        Ok(Some(BackgroundClaim {
            job,
            generation,
            cancellation,
        }))
    }

    pub(super) fn reserve_slot(
        db: &Connection,
        class: JobClass,
        token: &str,
        project: Option<&str>,
        job: Option<&str>,
    ) -> Result<bool, PersistenceServiceError> {
        Ok(db.execute(
            "INSERT OR IGNORE INTO runtime_slots(job_class,token,project_id,job_id,acquired_at) VALUES(?1,?2,?3,?4,?5)",
            params![class_name(class), token, project, job, Self::now_iso()],
        )? == 1)
    }

    pub(super) fn slot_guard(&self, token: String) -> SlotGuard {
        SlotGuard {
            service: self.clone(),
            token,
            notify: true,
        }
    }

    pub fn release_runtime_slot(&self, token: &str) -> Result<(), PersistenceServiceError> {
        let db = self.connection()?;
        let owner_ids: Option<(Option<String>, Option<String>)> = db
            .query_row(
                "SELECT s.job_id, j.pulsation_id
                 FROM runtime_slots s
                 LEFT JOIN jobs j ON j.id = s.job_id
                 WHERE s.token=?1",
                [token],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        db.execute("DELETE FROM runtime_slots WHERE token=?1", [token])?;
        if let Some((job_id, pulse_id)) = owner_ids {
            if let Some(id) = job_id {
                self.clear_execution_admission_state(&id);
            }
            if let Some(id) = pulse_id {
                self.clear_execution_admission_state(&id);
            }
        }
        self.disk_finished(token)
    }

    pub(super) fn job_slot_token(job: &Job) -> String {
        format!("{}:{}", job.id, job.attempts)
    }

    pub fn claim_next_pending_job(
        &self,
    ) -> Result<Option<(Job, CancellationToken)>, PersistenceServiceError> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Publication has principal priority. Unavailable/fenced jobs never consume attempts.
        // Unified admission (F28 2A): removes the single global `job_class='main'` slot ceiling,
        // orders eligible candidates by `Viewing > Developer > Background` (N78, N153), checks
        // global/project/RAM/disk/branch-switch capacity, and records a visible WaitReason on
        // every deferred execution while skipping poisoned items without stalling others.
        struct Candidate {
            job: Job,
            project: String,
            stage: String,
            origin_raw: String,
            active_rank: i64,
            order_index: usize,
        }
        let mut candidates: Vec<Candidate> = {
            let mut stmt = tx.prepare(
                "SELECT j.id,j.pulsation_id,j.kind,j.status,j.attempts,j.last_error,j.created_at,j.updated_at,j.started_at,j.finished_at,j.cancel_requested_at,j.available_at,p.project_id,p.stage,COALESCE(j.origin,'developer'),CASE WHEN s.active_pulsation_id=p.id THEN 0 ELSE 1 END
                 FROM jobs j JOIN pulsations p ON p.id=j.pulsation_id
                 JOIN projects owner ON owner.id=p.project_id AND owner.is_archived=0
                 JOIN project_pipeline_state s ON s.project_id=p.project_id
                 WHERE j.status='pending' AND j.cancellation_reason IS NULL
                   AND j.project_id=p.project_id AND j.input_revision=p.input_revision AND j.state_version=p.state_version
                   AND p.status IN ('planning','running') AND p.id IN (SELECT id FROM coordinated_pulsations)
                   AND s.base_state='ready'
                   AND NOT EXISTS(SELECT 1 FROM pulsation_preparation r WHERE r.pulsation_id=p.id AND r.review_state='pending')
                   AND NOT EXISTS(SELECT 1 FROM runtime_slots WHERE job_id=j.id)
                   AND NOT EXISTS(SELECT 1 FROM runtime_slots WHERE project_id=p.project_id AND job_class='main')
                   AND (j.kind='run_stage::'||p.stage OR (p.stage='SPECIFICATION' AND j.kind='run_stage::Specification'))
                   AND (j.available_at IS NULL OR j.available_at<=?1)
                   AND NOT EXISTS(SELECT 1 FROM artifact_publications o JOIN artifacts a ON a.id=o.artifact_id
                       WHERE o.job_class='main' AND o.pulsation_id=p.id AND a.acceptance='accepted' AND o.state NOT IN ('applied','cancelled'))
                 ORDER BY CASE WHEN s.active_pulsation_id=p.id THEN 0 ELSE 1 END,p.created_at,p.project_id,p.queue_sequence,j.id",
            )?;
            stmt.query_map([Self::now_iso()], |row| {
                let job = Self::map_job(row)?;
                Ok((
                    job,
                    row.get::<_, String>(12)?,
                    row.get::<_, String>(13)?,
                    row.get::<_, String>(14)?,
                    row.get::<_, i64>(15)?,
                ))
            })?
            .enumerate()
            .map(|(order_index, item)| {
                let (job, project, stage, origin_raw, active_rank) = item?;
                Ok::<_, rusqlite::Error>(Candidate {
                    job,
                    project,
                    stage,
                    origin_raw,
                    active_rank,
                    order_index,
                })
            })
            .collect::<Result<Vec<_>, _>>()?
        };

        let viewing = self.viewing_execution();
        let default_policy = crate::host::policy::resolve_agent_runtime_policy(None, "stage");
        candidates.sort_by_key(|candidate| {
            let is_viewing = viewing.as_deref().is_some_and(|v| {
                candidate.job.pulsation_id.as_deref() == Some(v) || candidate.job.id == v
            });
            let origin = crate::host::policy::JobOrigin::parse_db_value(&candidate.origin_raw)
                .unwrap_or(crate::host::policy::JobOrigin::Background);
            let priority = crate::host::admission::AdmissionPriority::classify(
                origin,
                &default_policy,
                is_viewing,
            );
            (priority, candidate.active_rank, candidate.order_index)
        });

        let mut selected = None;
        for mut candidate in candidates {
            let Some(pulse) = candidate.job.pulsation_id.clone() else {
                // Lesson 1: a poisoned row without a pulsation id gets a visible wait state
                // and never crashes or blocks subsequent healthy candidates.
                self.record_wait_reason(
                    &candidate.job.id,
                    crate::host::admission::WaitReason::PoisonedState {
                        detail: "Missing pulsation link on stage job.".to_owned(),
                    },
                );
                continue;
            };
            let Some(origin) =
                crate::host::policy::JobOrigin::parse_db_value(&candidate.origin_raw)
            else {
                self.record_wait_reason(
                    &pulse,
                    crate::host::admission::WaitReason::PoisonedState {
                        detail: format!("Invalid job origin '{}'.", candidate.origin_raw),
                    },
                );
                continue;
            };
            if self.user_cancellation_pending(&pulse) {
                self.clear_execution_admission_state(&pulse);
                continue;
            }
            if self.is_project_branch_switch_active(&candidate.project) {
                self.record_wait_reason(
                    &pulse,
                    crate::host::admission::WaitReason::BranchSwitch {
                        project_id: candidate.project.clone(),
                    },
                );
                continue;
            }
            let is_viewing = viewing
                .as_deref()
                .is_some_and(|v| v == pulse || v == candidate.job.id);
            let priority = crate::host::admission::AdmissionPriority::classify(
                origin,
                &default_policy,
                is_viewing,
            );
            let backend = Self::resolve_job_cli_backend_in_tx(
                &tx,
                &candidate.project,
                Some(&pulse),
                &candidate.job.kind,
            );
            let decision =
                self.admit_execution_in_tx(&tx, &candidate.project, &pulse, priority, backend)?;
            if !decision.is_admitted() {
                continue;
            }
            candidate.job.attempts += 1;
            let token = Self::job_slot_token(&candidate.job);
            let access = if matches!(candidate.stage.as_str(), "Code" | "Test" | "Integrator") {
                crate::host::disk::Access::Compile
            } else {
                crate::host::disk::Access::Write
            };
            if let Some(admission) =
                self.disk_admission(&tx, &candidate.project, "pulsation", &pulse, access, &token)?
            {
                selected = Some((candidate.job, candidate.project, candidate.stage, admission));
                break;
            } else {
                let reason = if self.host().paused(&pulse) {
                    crate::host::admission::WaitReason::DiskVolumePaused {
                        volume: candidate.project.clone(),
                    }
                } else {
                    crate::host::admission::WaitReason::DiskSpaceRed {
                        volume: candidate.project.clone(),
                    }
                };
                self.record_wait_reason(&pulse, reason);
            }
        }
        let Some((mut job, project, stage, admission)) = selected else {
            tx.commit()?;
            return Ok(None);
        };
        let pulse = job.pulsation_id.as_deref().expect("stage pulse");
        if stage != "Intake" {
            tx.execute("UPDATE project_pipeline_state SET active_pulsation_id=?2,state_version=state_version+1 WHERE project_id=?1 AND active_pulsation_id IS NULL",params![project,pulse])?;
        }
        let mut cancelled = Vec::new();
        if stage == "SPECIFICATION" {
            tx.execute(
                "UPDATE pulsations SET specification_started=1 WHERE id=?1",
                [pulse],
            )?;
            cancelled = Self::invalidate_preparation(&tx, pulse, "base_released")?;
            tx.execute("UPDATE pulsation_preparation SET prespec_state='skipped',skip_reason='skipped_no_predecessor' WHERE pulsation_id=?1 AND prespec_state='not_scheduled'",[pulse])?;
        }
        let token = Self::job_slot_token(&job);
        if !Self::reserve_slot(&tx, JobClass::Main, &token, Some(&project), Some(&job.id))? {
            return Ok(None);
        }
        let now = Self::now_iso();
        if let Err(error)=tx.execute("UPDATE jobs SET status='running',job_class='main',attempts=attempts+1,generation=generation+1,started_at=?2,cancel_requested_at=NULL,available_at=NULL,updated_at=?2 WHERE id=?1",params![job.id,now]){
            if error.sqlite_error_code()==Some(rusqlite::ErrorCode::DiskFull){
                drop(tx);
                self.pause_data_volume(&project,pulse)?;
                return Ok(None);
            }
            return Err(error.into());
        }
        let cancellation = CancellationToken::new();
        self.register_job_cancellation(&job.id, cancellation.clone());
        if let Err(error) = tx.commit() {
            self.unregister_job_cancellation(&job.id);
            if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
                self.pause_data_volume(&project, pulse)?;
                return Ok(None);
            }
            return Err(error.into());
        }
        admission.committed();
        self.signal_cancelled_jobs(&cancelled);
        job.status = JobStatus::Running;
        job.started_at = Some(now.clone());
        job.updated_at = now;
        job.available_at = None;
        job.cancel_requested_at = None;
        Ok(Some((job, cancellation)))
    }

    pub(super) fn check_project_admission(
        db: &Connection,
        pulse: &str,
    ) -> Result<(), PersistenceServiceError> {
        let admitted: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM coordinated_pulsations WHERE id=?1)",
            [pulse],
            |r| r.get(0),
        )?;
        if !admitted {
            return Err(invalid(
                "Project waiting for the base owner or an explicit reconciliation.",
            ));
        }
        Ok(())
    }

    fn requeue_disk_job(&self, job: &Job) -> Result<(), PersistenceServiceError> {
        self.flush_sky_stage();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Only refund the current, unaccepted claim. Keep the generation
        // fence monotone so a late completion cannot write after retry.
        if tx.execute(
                "UPDATE jobs SET status='pending',attempts=max(0,attempts-1),
                   state_version=(SELECT state_version FROM pulsations WHERE id=jobs.pulsation_id),
                   started_at=NULL,available_at=NULL,updated_at=?3
                   WHERE id=?1 AND attempts=?2 AND status='running' AND cancellation_reason IS NULL
                   AND EXISTS (SELECT 1 FROM pulsations WHERE id=jobs.pulsation_id
                         AND input_revision=jobs.input_revision AND status IN ('planning','running'))
                   AND NOT EXISTS (SELECT 1 FROM stage_acceptances WHERE job_id=?1)",
                params![job.id, job.attempts, Self::now_iso()],
            )? > 0
            {
                tx.execute("UPDATE agent_runs SET status='interrupted',updated_at=?2 WHERE job_id=?1 AND status='running'",
                    params![job.id,Self::now_iso()])?;
                self.close_sky_stage_in_tx(&tx, &job.id, true)?;
            }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn settle_disk_claim(&self, execution: &str) -> Result<(), PersistenceServiceError> {
        let claims = || {
            self.runtime_control
                .pending_disk_claims
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let Some(stalled) = claims().get(execution).cloned() else {
            return Ok(());
        };
        match stalled {
            super::PendingDiskClaim::Stage(job) => {
                self.requeue_disk_job(&job)?;
                self.release_runtime_slot(&Self::job_slot_token(&job))?;
            }
            super::PendingDiskClaim::Automation(claim) => {
                self.finish_automation_step(
                    &claim,
                    super::custom_pipeline_engine::StepResult::cancelled(),
                    false,
                    None,
                )?;
            }
        }
        claims().remove(execution);
        Ok(())
    }
    /// Covers setup failures before the agent-run/error handler exists. A released executor
    /// must not leave an unexplained running job holding the project until the next restart.
    pub(super) fn close_abandoned_claim(
        &self,
        job: &Job,
        error: &PersistenceServiceError,
    ) -> Result<(), PersistenceServiceError> {
        if let Some(pulse) = job.pulsation_id.as_deref()
            && (self.host().paused(pulse) || crate::host::disk::full_failure(error))
        {
            let project = self.project_of(pulse)?;
            if !self.host().paused(pulse) {
                self.pause_data_volume(&project, pulse)?;
            }
            match self.requeue_disk_job(job) {
                Err(e) if crate::host::disk::full_failure(&e) => {
                    self.runtime_control
                        .pending_disk_claims
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(
                            pulse.to_owned(),
                            super::PendingDiskClaim::Stage(Box::new(job.clone())),
                        );
                    return Ok(());
                }
                result => return result,
            }
        }
        let message = error.to_string();
        let message = message.as_str();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current: bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM jobs j JOIN pulsations p ON p.id=j.pulsation_id WHERE j.id=?1 AND j.attempts=?2 AND j.status='running' AND j.state_version=p.state_version AND j.input_revision=p.input_revision AND p.status IN ('planning','running') AND NOT EXISTS(SELECT 1 FROM stage_acceptances a WHERE a.job_id=j.id))",params![job.id,job.attempts],|r|r.get(0))?;
        if current {
            let pulse = job
                .pulsation_id
                .as_deref()
                .ok_or_else(|| invalid("Job without a pulsation"))?;
            let p = Self::find_pulsation_by_id(&tx, pulse)?
                .ok_or_else(|| invalid("Pulsation missing"))?;
            // Setup can die while the pulsation is still `planning`, before
            // `execute_claimed_job` performs Planning -> Running.
            let parked = Self::record_stage_failure_checkpoint(
                &tx,
                &p,
                p.stage,
                &job.id,
                None,
                crate::orchestration::FailureClass::ExecutorSetup,
                "executor_setup_failed",
                message,
            )?;
            if parked {
                tx.execute(
                    "UPDATE agent_runs SET status='awaiting_decision',updated_at=?2
                     WHERE job_id=?1 AND status='running'",
                    params![job.id, Self::now_iso()],
                )?;
            } else {
                Self::transition_pulsation(
                    &tx,
                    &p,
                    PulsationStatus::Failed,
                    p.stage,
                    "executor_setup_failed",
                    Some(message),
                )?;
                tx.execute(
                    "UPDATE pulsations SET terminal_reason='executor_setup_failed' WHERE id=?1",
                    [pulse],
                )?;
                tx.execute("UPDATE jobs SET status='failed',last_error=?2,finished_at=?3,updated_at=?3 WHERE id=?1",params![job.id,message,Self::now_iso()])?;
                tx.execute("UPDATE agent_runs SET status='failed',updated_at=?2 WHERE job_id=?1 AND status='running'",params![job.id,Self::now_iso()])?;
                Self::mark_effects_for_review(&tx, pulse, "executor_failed_with_effects")?;
                Self::enqueue_learning(&tx, pulse)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn release_safe_owner(
        db: &Connection,
        pulse: &str,
    ) -> Result<(), PersistenceServiceError> {
        db.execute("UPDATE project_pipeline_state SET active_pulsation_id=NULL,state_version=state_version+1 WHERE active_pulsation_id=?1 AND base_state<>'needs_review' AND EXISTS(SELECT 1 FROM pulsations p WHERE p.id=?1 AND p.status IN ('done','failed'))",[pulse])?;
        Self::block_held_successors(db)?;
        let project: String = db.query_row(
            "SELECT project_id FROM pulsations WHERE id=?1",
            [pulse],
            |r| r.get(0),
        )?;
        crate::feature_forge::service::release_failed(db, &project)?;
        Ok(())
    }

    pub(super) fn block_held_successors(db: &Connection) -> Result<(), PersistenceServiceError> {
        db.execute("UPDATE project_pipeline_state SET base_state='needs_review',blocking_reason='remaining_legacy_owners',state_version=state_version+1 WHERE active_pulsation_id IS NULL AND base_state<>'needs_review' AND EXISTS(SELECT 1 FROM pulsations p WHERE p.project_id=project_pipeline_state.project_id AND p.coordination_hold=1 AND p.status NOT IN ('done','failed'))",[])?;
        Ok(())
    }

    /// Called only at startup, before any executor exists and under the `AppCore` lock.
    pub(super) fn recover_coordination(db: &Connection) -> Result<(), PersistenceServiceError> {
        db.execute("DELETE FROM runtime_slots", [])?;
        // A durable terminal owner is released only if its effects have already been reviewed.
        db.execute("UPDATE project_pipeline_state SET active_pulsation_id=NULL,state_version=state_version+1 WHERE base_state<>'needs_review' AND active_pulsation_id IN (SELECT id FROM pulsations WHERE status IN ('done','failed'))",[])?;
        Self::block_held_successors(db)?;
        Ok(())
    }
}
