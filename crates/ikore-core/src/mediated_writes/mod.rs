//! Host authority over checkout edits. Callers pass host-issued read receipts,
//! never an agent-supplied digest, account, root or execution identifier.
pub(crate) mod atomic;
mod commands;
mod history;
mod liveness;
mod ownership;
mod sky;
use crate::{
    orchestration::{
        ContentSha256, RelativeSourcePath, composition::review_policy, publication::safe_target,
    },
    persistence_service::{PersistenceService, PersistenceServiceError as Error},
};
pub use history::{ExecutionFile, FileDiff, Preview, Record, Rollback};
use ikore_contracts::identity::{AgentLabel, AgentRunRef};
pub use liveness::Liveness;
pub(crate) use ownership::owners;
pub use ownership::{Outcome, Waiting};
use rusqlite::{Connection, TransactionBehavior};
pub(crate) use sky::SkyJournal;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Author {
    Before,
    Developer,
    Agent {
        id: String,
        name: String,
        version: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    pub execution: String,
    pub author: Author,
}
impl Actor {
    pub fn for_run(run: &AgentRunRef, label: &AgentLabel, version: &str) -> Self {
        Self::agent(
            run.execution_id.as_str(),
            run.agent_id.as_str(),
            label.as_str(),
            version,
        )
    }
    /// Legacy jobs have stable stage keys but no `AgentRunRef`.
    pub fn agent(execution: &str, id: &str, name: &str, version: &str) -> Self {
        Self {
            execution: execution.into(),
            author: Author::Agent {
                id: id.into(),
                name: name.into(),
                version: version.into(),
            },
        }
    }
    pub fn developer(execution: &str) -> Self {
        Self {
            execution: execution.into(),
            author: Author::Developer,
        }
    }
}
#[derive(Clone)]
pub struct Receipt {
    project: String,
    actor: Actor,
    relative: String,
    before: Option<String>,
}
impl Receipt {
    pub fn content(&self) -> Option<&str> {
        self.before.as_deref()
    }
    pub fn path(&self) -> &str {
        &self.relative
    }
    fn check(&self, p: &str, a: &Actor, root: &Path) -> Result<(), Error> {
        if self.project != p || &self.actor != a {
            return Err(invalid("Wrong execution, project or agent."));
        }
        if current(root, &self.relative)? != self.before {
            return Err(invalid(format!(
                "{} changed. Read it again.",
                self.relative
            )));
        }
        Ok(())
    }
}
fn invalid(message: impl Into<String>) -> Error {
    Error::Validation(message.into())
}
fn hash(value: &str) -> String {
    ContentSha256::of(value.as_bytes()).as_str().into()
}
const MAX_BYTES: usize = 1024 * 1024;
fn validate_text(value: &str) -> Result<(), Error> {
    if value.len() > MAX_BYTES || value.contains('\0') {
        return Err(invalid("Expected a text file up to 1 MiB."));
    }
    Ok(())
}
pub(crate) fn current(root: &Path, relative: &str) -> Result<Option<String>, Error> {
    let target = safe_target(root, relative, false)?;
    let file = match fs::File::open(&target) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if !file.metadata()?.is_file() {
        return Err(invalid("Expected a regular file."));
    }
    let mut text = String::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_string(&mut text)?;
    validate_text(&text)?;
    Ok(Some(text))
}

fn root(db: &Connection, p: &str) -> Result<PathBuf, Error> {
    Ok(PathBuf::from(db.query_row(
        "SELECT workspace_path FROM projects WHERE id=?1 AND is_archived=0",
        [p],
        |r| r.get::<_, String>(0),
    )?))
}
pub(crate) fn apply(
    root: &Path,
    path: &str,
    before: Option<&str>,
    after: Option<&str>,
) -> Result<(), Error> {
    let target = safe_target(root, path, after.is_some())?;
    atomic::replace(
        &target,
        before.map(str::as_bytes),
        after.map(str::as_bytes),
        || {
            if target != safe_target(root, path, false)? {
                return Err(invalid("Changed publication target."));
            }
            Ok(())
        },
    )
}
impl PersistenceService {
    pub fn read_for_write(
        &self,
        project: &str,
        actor: &Actor,
        path: &str,
    ) -> Result<Receipt, Error> {
        let relative = RelativeSourcePath::new(path)
            .map_err(|_| invalid("Invalid path."))?
            .as_str()
            .to_owned();
        if review_policy::is_review_policy_path(&relative) && actor.author != Author::Developer {
            return Err(invalid("REVIEW.md is developer policy."));
        }
        let db = self.connection()?;
        // F28 3A: an agent never rewrites a pipeline definition, its own included, by any
        // spelling of the path (short names, case).
        if actor.author != Author::Developer
            && crate::pipeline_files::resolves_to_definition(&root(&db, project)?, &relative)
        {
            return Err(invalid("Pipeline definitions are developer policy."));
        }
        ownership::active(&db, project, &actor.execution)?;
        crate::git_tool::base::guard(&db, project, &actor.execution)?;
        let before = current(&root(&db, project)?, &relative)?;
        Ok(Receipt {
            project: project.into(),
            actor: actor.clone(),
            relative,
            before,
        })
    }

    pub fn write_read_version(
        &self,
        p: &str,
        a: &Actor,
        receipt: &Receipt,
        after: Option<&str>,
    ) -> Result<Outcome, Error> {
        if let Some(text) = after {
            validate_text(text)?;
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.check_writer_available(&tx, p, a)?;
        let root = root(&tx, p)?;
        receipt.check(p, a, &root)?;
        let outcome = ownership::claim(
            &tx,
            p,
            &a.execution,
            std::slice::from_ref(&receipt.relative),
        )?;
        if outcome != Outcome::Applied {
            tx.commit()?;
            return Ok(outcome);
        }
        let seq = history::prepare(&tx, p, a, receipt.path(), receipt.content(), after)?;
        // Commit the intent first. Recovery must never label an interrupted
        // replacement safe for rollback merely because the process died.
        tx.commit()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.check_writer_available(&tx, p, a)?;
        if !ownership::owned(&tx, p, &a.execution)?
            .iter()
            .any(|s| ownership::key(s) == ownership::key(&receipt.relative))
        {
            return Err(invalid("Write no longer owned."));
        }
        let result = apply(&root, receipt.path(), receipt.content(), after);
        if result.as_ref().is_err_and(crate::host::disk::full_failure) {
            self.pause_volume(&tx, &root, p, &a.execution)?;
        }
        history::complete_write(&tx, seq, &result)?;
        tx.commit()?;
        result?;
        Ok(Outcome::Applied)
    }
    fn check_writer_available(&self, db: &Connection, p: &str, a: &Actor) -> Result<(), Error> {
        ownership::active(db, p, &a.execution)?;
        if self.host().paused(&a.execution) {
            return Err(invalid("Execution paused for disk space."));
        }
        crate::git_tool::base::guard(db, p, &a.execution)?;
        if self.is_project_branch_switch_active(p) {
            return Err(invalid("Branch switch in progress."));
        }
        if self.host().closing() || self.cleaning_project(p) {
            return Err(invalid("Project closing or cleanup in progress."));
        }
        let running: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM write_commands WHERE project=?1 AND execution=?2)",
            [p, &a.execution],
            |r| r.get(0),
        )?;
        if running {
            return Err(invalid("Command still editing."));
        }
        Ok(())
    }
}

/// Existing outbox publishers already serialize with an IMMEDIATE transaction.
/// Reuse that boundary instead of opening a second writer from the same thread.
pub(crate) struct Publisher<'a> {
    pub db: &'a Connection,
    pub project: &'a str,
    pub actor: Actor,
}
pub(crate) enum PublicationAdmission {
    Inactive,
    Changed,
    Stopped(String),
    Waiting,
    Ready,
}

impl Publisher<'_> {
    /// The serial outbox is retried with the same identity and path. Only
    /// that caller may persist a ticket when admission is deferred.
    pub(crate) fn admit_outbox(
        &self,
        root: &std::path::Path,
        path: &String,
    ) -> Result<PublicationAdmission, Error> {
        use crate::git_tool::base::{State, pin};
        let (db, p, e) = (self.db, self.project, self.actor.execution.as_str());
        if !ownership::is_active(db, p, e)? {
            return Ok(PublicationAdmission::Inactive);
        }
        Ok(match pin(db, p, e, root)? {
            State::BaseChanged => PublicationAdmission::Changed,
            State::Stopped(message) => PublicationAdmission::Stopped(message),
            State::Ready => match ownership::claim_pinned(db, p, e, std::slice::from_ref(path))? {
                Outcome::Applied => PublicationAdmission::Ready,
                _ => PublicationAdmission::Waiting,
            },
        })
    }
    pub fn reserve(&self, paths: &[String]) -> Result<Outcome, Error> {
        ownership::claim(self.db, self.project, &self.actor.execution, paths)
    }
    pub fn record(
        &self,
        path: &str,
        before: Option<&str>,
        after: Option<&str>,
        write: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let id = history::prepare(self.db, self.project, &self.actor, path, before, after)?;
        let outcome = write();
        history::complete_write(self.db, id, &outcome)?;
        outcome
    }
    pub fn finish(&self) -> Result<(), Error> {
        ownership::end(self.db, self.project, &self.actor.execution, false)
    }
}
