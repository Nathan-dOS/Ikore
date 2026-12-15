use super::{
    Actor, Error, Outcome, PersistenceService, Receipt, TransactionBehavior, current, hash,
    history, invalid, ownership, root,
};
use crate::toolbox::{approval::Declaration, command::Output};
use rusqlite::params;
use tokio_util::sync::CancellationToken;
impl PersistenceService {
    /// The host supplies the complete footprint. The agent cannot shrink it.
    /// Grant the set only after approval, so a slow prompt cannot stale the check.
    pub async fn run_rewriter(
        &self,
        p: &str,
        a: &Actor,
        item: &Declaration,
        reads: &[Receipt],
        stop: &CancellationToken,
    ) -> Result<Output, Error> {
        let resolved = self.authorize_command(p, item, None, stop).await?;
        self.execute_rewriter(p, a, item, reads, stop, resolved)
            .await
    }
    pub(crate) async fn execute_rewriter(
        &self,
        p: &str,
        a: &Actor,
        item: &Declaration,
        reads: &[Receipt],
        stop: &CancellationToken,
        resolved: crate::toolbox::command::Resolved,
    ) -> Result<Output, Error> {
        let paths = reads.iter().map(|r| r.relative.clone()).collect::<Vec<_>>();
        let (root, seqs) = {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            self.check_writer_available(&tx, p, a)?;
            let root = root(&tx, p)?;
            for r in reads {
                r.check(p, a, &root)?;
            }
            if ownership::claim(&tx, p, &a.execution, &paths)? != Outcome::Applied {
                return Err(invalid(
                    "Waiting for all rewrite targets. Check the file queue.",
                ));
            }
            tx.execute(
                "INSERT INTO write_commands(project,execution) VALUES(?1,?2)",
                [p, &a.execution],
            )?;
            let seqs = reads
                .iter()
                .map(|r| history::prepare(&tx, p, a, r.path(), r.content(), None))
                .collect::<Result<Vec<_>, _>>()?;
            tx.commit()?;
            (root, seqs)
        };
        let result = self.execute_command(p, item, resolved, stop).await;
        // Reconcile even on a nonzero exit. Untouched targets are not writes.
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (r, id) in reads.iter().zip(seqs) {
            match current(&root, r.path()) {
                Ok(after) if after == r.before => {
                    tx.execute("DELETE FROM write_history WHERE seq=?1", [id])?;
                }
                Ok(after) => {
                    tx.execute("UPDATE write_history SET state='applied',after_blob=?2,after_hash=?3 WHERE seq=?1",
                    params![id,after.as_deref().map(str::as_bytes),after.as_deref().map(hash)])?;
                }
                Err(_) => history::complete(&tx, id, false)?,
            }
        }
        tx.execute(
            "DELETE FROM write_commands WHERE project=?1 AND execution=?2",
            [p, &a.execution],
        )?;
        tx.commit()?;
        result
    }
    /// A command reported a path without a host-captured preimage. Never
    /// interpret this as proof that the command created the file.
    pub fn unverified_command_change(&self, p: &str, a: &Actor, path: &str) -> Result<(), Error> {
        let receipt = self.read_for_write(p, a, path)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = history::prepare(&tx, p, a, receipt.path(), None, receipt.content())?;
        history::complete(&tx, id, false)?;
        Ok(tx.commit()?)
    }
}
