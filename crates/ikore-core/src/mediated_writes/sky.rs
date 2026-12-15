//! Sky keeps its journal, checkout guard and validation. Do not hold the
//! history transaction during embedding, indexing or the checkout guard.
use super::{
    Actor, Error, Outcome, PersistenceService, TransactionBehavior, current, hash, history,
    invalid, ownership, root,
};
use ikore_sky::tools::{
    ExecutionId, PublicationPhaseEvent, PublicationProbe, ToolErrorCode, ToolErrorEnvelope,
};
use rusqlite::params;

pub(crate) struct SkyJournal<'a> {
    service: Option<&'a PersistenceService>,
    project: &'a str,
    actor: Actor,
    disk_full: bool,
    pending: Vec<(String, Option<String>, i64)>,
}
fn unavailable(_: Error) -> ToolErrorEnvelope {
    ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable)
}
impl<'a> SkyJournal<'a> {
    pub(crate) fn new(
        service: Option<&'a PersistenceService>,
        project: &'a str,
        execution: &ExecutionId,
    ) -> Self {
        Self {
            service,
            project,
            actor: Actor::agent(&execution.0, "sky", "Sky", env!("CARGO_PKG_VERSION")),
            disk_full: false,
            pending: vec![],
        }
    }
    pub(crate) fn finish(&mut self, applied: bool) -> Result<(), ToolErrorEnvelope> {
        self.reconcile(applied).map_err(unavailable)
    }
    fn begin(&mut self, paths: &[String]) -> Result<(), Error> {
        let Some(service) = self.service else {
            return Ok(());
        };
        if !self.pending.is_empty() {
            self.reconcile(false)?;
        }
        if paths.is_empty() {
            return Ok(());
        }
        let mut db = service.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        service.check_writer_available(&tx, self.project, &self.actor)?;
        let root = root(&tx, self.project)?;
        if ownership::claim(&tx, self.project, &self.actor.execution, paths)? != Outcome::Applied {
            return Err(invalid("Waiting for Sky publication targets."));
        }
        let mut pending = vec![];
        for path in paths {
            let before = current(&root, path)?;
            let id = history::prepare(
                &tx,
                self.project,
                &self.actor,
                path,
                before.as_deref(),
                None,
            )?;
            pending.push((path.clone(), before, id));
        }
        tx.commit()?;
        self.pending = pending;
        Ok(())
    }
    fn reconcile(&mut self, applied: bool) -> Result<(), Error> {
        let Some(service) = self.service else {
            return Ok(());
        };
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut db = service.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let root = root(&tx, self.project)?;
        for (path, before, id) in &self.pending {
            match current(&root, path) {
                Ok(after) if after == *before => {
                    tx.execute("DELETE FROM write_history WHERE seq=?1", [id])?;
                }
                Ok(after) if applied => {
                    tx.execute("UPDATE write_history SET state='applied',after_blob=?2,after_hash=?3 WHERE seq=?1",
                    params![id,after.as_deref().map(str::as_bytes),after.as_deref().map(hash)])?;
                }
                _ => history::complete(&tx, *id, false)?,
            }
        }
        if self.disk_full {
            service.pause_volume(&tx, &root, self.project, &self.actor.execution)?;
            self.disk_full = false;
        } else {
            ownership::end(&tx, self.project, &self.actor.execution, false)?;
        }
        tx.commit()?;
        self.pending.clear();
        Ok(())
    }
}
impl PublicationProbe for SkyJournal<'_> {
    fn write_failure(&mut self, message: &str) {
        self.disk_full = crate::host::disk::full_message(message);
    }
    fn record(&mut self, _event: PublicationPhaseEvent) {}
    fn before_batch(&mut self, paths: &[String]) -> Result<(), ToolErrorEnvelope> {
        self.begin(paths).map_err(unavailable)
    }
}
