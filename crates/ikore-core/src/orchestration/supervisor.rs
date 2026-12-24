//! One AppCore-owned supervisor; futures are joined, never detached lane tasks.
use super::{
    CancellationToken, Duration, PersistenceService, PersistenceServiceError, coordination, sleep,
};
use crate::orchestration::JobClass;
use crate::orchestration::panic_guard::catching_panics;

/// Events the redaction repair looks at in one round of the background lane.
const REDACTION_REPAIR_BATCH: usize = 200;

#[cfg(test)]
#[path = "supervisor_panic_tests.rs"]
mod panic_tests;

impl PersistenceService {
    pub async fn run_job_worker_loop(&self) {
        self.run_job_worker_until(CancellationToken::new()).await;
    }

    pub async fn run_job_worker_until(&self, cancellation: CancellationToken) {
        // Feature 25: the automation lane admits pipeline steps by its own
        // places, so the main lane's single slot never waits for them (E3).
        tokio::join!(
            self.run_execution_lane(JobClass::Main, &cancellation),
            self.run_execution_lane(JobClass::Background, &cancellation),
            self.run_automation_lane(&cancellation),
        );
    }

    async fn run_execution_lane(&self, class: JobClass, shutdown: &CancellationToken) {
        if class == JobClass::Main {
            self.run_main_execution_lane(shutdown).await;
            return;
        }
        loop {
            // Register BEFORE inspection so a release between inspection and await is not lost.
            let notified = self.scheduler_wakeup().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if shutdown.is_cancelled() {
                break;
            }
            if !self.host().can_claim() {
                tokio::select! { _ = shutdown.cancelled()=>break, _=sleep(Duration::from_millis(250))=>continue }
            }
            // This lane runs inline: an uncaught panic here would take every lane down.
            match catching_panics(self.process_knowledge_background(shutdown))
                .await
                .unwrap_or_else(|reason| Err(coordination::invalid(reason)))
            {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => eprintln!("supervisor {:?}: {error}", class),
            }
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = &mut notified => {},
                _ = sleep(Duration::from_secs(1)) => {},
            }
        }
    }

    /// Runs admitted main-lane jobs concurrently in a bounded `JoinSet` up to the unified
    /// global/project/RAM ceiling (`N34`, `N78`, `N150`), while preserving publication priority
    /// and joining every spawned future cleanly before returning on shutdown.
    async fn run_main_execution_lane(&self, shutdown: &CancellationToken) {
        let mut in_flight = tokio::task::JoinSet::new();
        loop {
            let notified = self.scheduler_wakeup().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if shutdown.is_cancelled() {
                break;
            }
            if !self.host().can_claim() {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    Some(_) = in_flight.join_next(), if !in_flight.is_empty() => continue,
                    _ = sleep(Duration::from_millis(250)) => continue,
                }
            }
            // Publication always has principal priority before new jobs are claimed.
            let service = self.clone();
            let stop = shutdown.clone();
            let published = match tokio::task::spawn_blocking(move || {
                service.prune_disk_queue()?;
                service.reconcile_publications_until(Some(&stop))
            })
            .await
            {
                Ok(Ok(progressed)) => progressed,
                Ok(Err(error)) => {
                    eprintln!("supervisor Main publication: {error}");
                    false
                }
                Err(error) => {
                    eprintln!("supervisor Main publication interrupted: {error}");
                    false
                }
            };
            if shutdown.is_cancelled() {
                break;
            }
            // G2 / I25 / N105: lightweight batched quota-reset resumption (2 every 10 s in
            // Viewing > Developer > Background priority order) before claiming pending jobs.
            let service = self.clone();
            let resumed_quota = match tokio::task::spawn_blocking(move || {
                service.step_quota_resume_batches()
            })
            .await
            {
                Ok(Ok(report)) => !report.dispatched.is_empty(),
                Ok(Err(error)) => {
                    eprintln!("supervisor Main quota resume: {error}");
                    false
                }
                Err(error) => {
                    eprintln!("supervisor Main quota resume interrupted: {error}");
                    false
                }
            };
            if shutdown.is_cancelled() {
                break;
            }
            let mut spawned_any = false;
            loop {
                if shutdown.is_cancelled() {
                    break;
                }
                let service = self.clone();
                match tokio::task::spawn_blocking(move || service.claim_next_pending_job()).await {
                    Ok(Ok(Some((job, cancellation)))) => {
                        spawned_any = true;
                        let service = self.clone();
                        let stop = shutdown.clone();
                        in_flight.spawn(async move {
                            if let Err(error) = service
                                .execute_claimed_main_job(job, cancellation, Some(&stop))
                                .await
                            {
                                eprintln!("supervisor Main job: {error}");
                            }
                        });
                    }
                    Ok(Ok(None)) => break,
                    Ok(Err(error)) => {
                        eprintln!("supervisor Main claim: {error}");
                        break;
                    }
                    Err(error) => {
                        eprintln!("supervisor Main claim interrupted: {error}");
                        break;
                    }
                }
            }
            if published || resumed_quota || spawned_any {
                continue;
            }
            tokio::select! {
                _ = shutdown.cancelled() => break,
                Some(_) = in_flight.join_next(), if !in_flight.is_empty() => {},
                _ = &mut notified => {},
                _ = sleep(Duration::from_secs(1)) => {},
            }
        }
        // Stop claiming new work on shutdown and drain every in-flight future cleanly
        // (explicit cancellation continues to go through `cancel_all_active_jobs()`).
        while in_flight.join_next().await.is_some() {}
    }

    async fn execute_claimed_main_job(
        &self,
        job: super::Job,
        cancellation: CancellationToken,
        shutdown: Option<&CancellationToken>,
    ) -> Result<bool, PersistenceServiceError> {
        let _slot = self.slot_guard(Self::job_slot_token(&job));
        if shutdown.is_some_and(CancellationToken::is_cancelled) {
            cancellation.cancel();
        }
        if let Some(pulse) = job.pulsation_id.clone() {
            let s = self.clone();
            if let Ok(Err(error)) = tokio::task::spawn_blocking(move || {
                let project = s.project_of(&pulse)?;
                s.retire_outputs(&project, "pulsation", &pulse)
            })
            .await
            {
                eprintln!("Deferred temporary file cleanup: {error}");
            }
        }
        // A panic ends this job as a failure; the other jobs of the lane keep running.
        let result = catching_panics(self.process_claimed_job(&job, &cancellation))
            .await
            .unwrap_or_else(|reason| Err(coordination::invalid(reason)));
        self.unregister_job_cancellation(&job.id);
        if let Err(error) = &result {
            self.close_abandoned_claim(&job, error)?;
            if job
                .pulsation_id
                .as_deref()
                .is_some_and(|p| self.host().paused(p))
            {
                return Ok(true);
            }
        }
        result.map(|_| true)
    }

    #[cfg(test)]
    pub(crate) async fn process_next_pending_job(&self) -> Result<(), PersistenceServiceError> {
        self.process_next_pending_job_until(None).await.map(|_| ())
    }

    async fn process_knowledge_background(
        &self,
        shutdown: &CancellationToken,
    ) -> Result<bool, PersistenceServiceError> {
        // ADR-036: a seal is a few local reads and one signature; it goes
        // first so a long knowledge job never delays it, and a busy database
        // only postpones it without holding the rest of the lane.
        let service = self.clone();
        match tokio::task::spawn_blocking(move || service.seal_next_attestation())
            .await
            .map_err(|e| coordination::invalid(e.to_string()))?
        {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) => eprintln!("attestation sealing postponed: {error}"),
        }
        // Rows written before their texts were redacted (timeline events, permission refusals,
        // CLI subagent runs, agent summaries) are repaired here, a batch at a time, once.
        let service = self.clone();
        match tokio::task::spawn_blocking(move || {
            service.step_redaction_repair(REDACTION_REPAIR_BATCH)
        })
        .await
        .map_err(|e| coordination::invalid(e.to_string()))?
        {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) => eprintln!("redaction repair postponed: {error}"),
        }
        // ADR-037 M4: a finished pulsation's digest, once its seal settled,
        // so the digest records the seal's outcome.
        let service = self.clone();
        match tokio::task::spawn_blocking(move || service.digest_next_pulsation())
            .await
            .map_err(|e| coordination::invalid(e.to_string()))?
        {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) => eprintln!("pulsation digest postponed: {error}"),
        }
        // G11 / I44 / N124: keep the separate FTS5 history cache up to date in bounded batches
        // off the event write path (never rebuilt inline by `search_history_fts`).
        let service = self.clone();
        match tokio::task::spawn_blocking(move || {
            service.step_history_fts_background(
                crate::host::history_fts::DEFAULT_FTS_SUPERVISOR_MAX_BATCHES,
                crate::host::history_fts::DEFAULT_FTS_SUPERVISOR_BATCH_SIZE,
            )
        })
        .await
        .map_err(|e| coordination::invalid(e.to_string()))?
        {
            Ok(report) if report.indexed_events > 0 || report.rebuilt_from_scratch => {
                return Ok(true);
            }
            Ok(_) => {}
            Err(error) => eprintln!("history FTS5 background sync postponed: {error}"),
        }
        if self.process_anticipation(shutdown).await? {
            return Ok(true);
        }
        if shutdown.is_cancelled() {
            return Ok(false);
        }
        // A developer is waiting at the checkpoint the note is about.
        if self.process_visualization(shutdown).await? {
            return Ok(true);
        }
        if self.process_learning(shutdown).await? {
            return Ok(true);
        }
        if self.process_brownfield_mapping(shutdown).await? {
            return Ok(true);
        }
        self.process_brownfield_resolution(shutdown).await
    }

    #[cfg(test)]
    async fn process_next_pending_job_until(
        &self,
        shutdown: Option<&CancellationToken>,
    ) -> Result<bool, PersistenceServiceError> {
        // The blocking host publication is awaited even during shutdown. It checks cancellation
        // between bounded atomic units; aborting spawn_blocking would not stop filesystem writes.
        let service = self.clone();
        let stop = shutdown.cloned();
        let published = tokio::task::spawn_blocking(move || {
            service.prune_disk_queue()?;
            service.reconcile_publications_until(stop.as_ref())
        })
        .await
        .map_err(|e| coordination::invalid(format!("Publicador interrompido: {e}")))??;
        if shutdown.is_some_and(CancellationToken::is_cancelled) {
            return Ok(false);
        }
        let service = self.clone();
        let claim = tokio::task::spawn_blocking(move || service.claim_next_pending_job())
            .await
            .map_err(|e| coordination::invalid(format!("Claim interrompido: {e}")))??;
        let Some((job, cancellation)) = claim else {
            return Ok(published);
        };
        self.execute_claimed_main_job(job, cancellation, shutdown)
            .await
    }
}
