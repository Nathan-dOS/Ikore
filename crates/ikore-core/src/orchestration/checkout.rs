//! A queued writer has no executor to consume a pause. Park it in the
//! transaction which observes the change, before another claim can start.
use super::{PersistenceService, PersistenceServiceError as Error, PulsationStatus};
use crate::orchestration::FailureClass;
use rusqlite::{OptionalExtension, Transaction, params};

const CHANGED: &str = "base_changed: the checkout changed. Review the new base.";

impl PersistenceService {
    pub(crate) fn park_pending_checkout(
        tx: &Transaction<'_>,
        project: &str,
        execution: &str,
    ) -> Result<bool, Error> {
        if let Some(current) = Self::find_pulsation_by_id(tx, execution)? {
            if current.project_id != project
                || !matches!(
                    current.status,
                    PulsationStatus::Planning | PulsationStatus::Running
                )
            {
                return Ok(false);
            }
            // A final, approved integration has no next job. Its producer
            // stays done and Retry resumes the outbox, never the agent.
            let job: Option<String> = tx.query_row(
                "SELECT j.id FROM jobs j JOIN pulsations p ON p.id=j.pulsation_id
                 WHERE p.id=?1 AND j.job_class='main' AND j.input_revision=p.input_revision
                   AND j.cancellation_reason IS NULL AND (
                     (j.status='pending' AND j.state_version=p.state_version
                      AND (j.kind='run_stage::'||p.stage OR (p.stage='SPECIFICATION' AND j.kind='run_stage::Specification')))
                     OR (j.status='done' AND EXISTS (
                       SELECT 1 FROM checkpoints c WHERE c.id=p.integration_checkpoint_id
                         AND c.producer_job_id=j.id AND c.status='approved')))
                 LIMIT 1", [execution], |row| row.get(0)).optional()?;
            let Some(job) = job else { return Ok(false) };
            let parked = Self::record_stage_failure_checkpoint(
                tx,
                &current,
                current.stage,
                &job,
                None,
                FailureClass::StaleInput,
                "base_changed",
                CHANGED,
            )?;
            if parked {
                tx.execute(
                    "UPDATE artifact_publications SET last_error='base_changed'
                    WHERE pulsation_id=?1 AND state IN ('pending','applying')",
                    [execution],
                )?;
            }
            return Ok(parked);
        }

        let step: Option<(String, String, String)> = tx
            .query_row(
                "SELECT s.kind,s.step_id,r.resolved_definition_json
             FROM custom_pipeline_runs r JOIN custom_pipeline_step_runs s ON s.run_id=r.id
             WHERE r.project_id=?1 AND r.id=?2 AND r.status IN ('queued','running')
               AND s.step_index=r.current_step AND s.status='queued'",
                [project, execution],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let now = Self::now_iso();
        if let Some((kind, id, json)) = step {
            if !crate::sky_host::branch::is_writing_pipeline_step(&kind, &id, &json) {
                return Ok(false);
            }
            tx.execute("UPDATE custom_pipeline_step_runs SET status='interrupted',error=?2,finished_at=?3
                WHERE run_id=?1 AND status='queued' AND step_index=(SELECT current_step FROM custom_pipeline_runs WHERE id=?1)",
                params![execution,CHANGED,now])?;
            tx.execute("UPDATE custom_pipeline_runs SET status='interrupted',error=?2,updated_at=?3,finished_at=NULL WHERE id=?1",
                params![execution,CHANGED,now])?;
            return Ok(true);
        }
        // Background work has no interactive stage. Leave a durable
        // diagnostic and terminate this obsolete request.
        let kind:Option<String> = tx.query_row(
            "SELECT kind FROM jobs WHERE id=?1 AND project_id=?2 AND job_class='background' AND status='pending'",
            [execution,project], |r| r.get(0)).optional()?;
        if kind
            .as_deref()
            .is_some_and(crate::sky_host::branch::job_kind_writes_checkout)
        {
            tx.execute("UPDATE jobs SET status='failed',last_error=?2,finished_at=?3,updated_at=?3 WHERE id=?1",
                params![execution,CHANGED,now])?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn cancel_inactive_publication(
        tx: &Transaction<'_>,
        pulse: &str,
        reason: &str,
    ) -> Result<(), Error> {
        let now = Self::now_iso();
        let current = Self::find_pulsation_by_id(tx, pulse)?
            .ok_or_else(|| Error::NotFound("Pulsation missing".into()))?;
        tx.execute("UPDATE artifacts SET publication_state='not_required' WHERE id IN (
            SELECT artifact_id FROM artifact_publications WHERE pulsation_id=?1 AND state IN ('pending','applying'))", [pulse])?;
        tx.execute(
            "UPDATE artifact_publications SET state='cancelled',last_error=?2,updated_at=?3
            WHERE pulsation_id=?1 AND state IN ('pending','applying')",
            params![pulse, reason, now],
        )?;
        tx.execute("UPDATE jobs SET status='failed',cancellation_reason='superseded',last_error=?2,finished_at=?3,updated_at=?3
            WHERE pulsation_id=?1 AND status IN ('pending','interrupted')",params![pulse,reason,now])?;
        tx.execute("UPDATE checkpoints SET status='rejected',updated_at=?2 WHERE pulsation_id=?1 AND status='waiting'",params![pulse,now])?;
        tx.execute(
            "UPDATE stage_failure_requests SET decision='abort',resolved_at=?2,updated_at=?2
            WHERE pulsation_id=?1 AND decision IS NULL",
            params![pulse, now],
        )?;
        Self::transition_pulsation(
            tx,
            &current,
            PulsationStatus::Failed,
            current.stage,
            reason,
            Some(reason),
        )?;
        tx.execute(
            "UPDATE pulsations SET terminal_reason=?2 WHERE id=?1",
            [pulse, reason],
        )?;
        Self::mark_effects_for_review(tx, pulse, reason)?;
        Ok(())
    }
}
