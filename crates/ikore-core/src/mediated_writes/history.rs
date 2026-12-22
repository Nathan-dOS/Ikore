use super::{
    Actor, Author, Connection, Error, Liveness, Outcome, Path, PersistenceService,
    TransactionBehavior, apply, current, hash, invalid, ownership, root,
};
use ikore_contracts::line_diff::{LineDiff, line_authors, unified};
use rusqlite::params;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub seq: i64,
    pub writer: Actor,
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub before_hash: Option<String>,
    pub after_hash: Option<String>,
    pub at: String,
    pub applied: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rollback {
    KnownRollback,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub diff: LineDiff,
    pub authors: Option<Vec<Author>>,
    pub rollback: Rollback,
    last: i64,
    disk: Option<Option<String>>,
    latest: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    head: crate::git_tool::base::Head,
    project: String,
    execution: String,
    owned: Vec<String>,
    pub question: String,
    pub files: Vec<FileDiff>,
}

pub(super) fn prepare(
    db: &Connection,
    p: &str,
    a: &Actor,
    path: &str,
    before: Option<&str>,
    after: Option<&str>,
) -> Result<i64, Error> {
    let (kind, id, name, version) = match &a.author {
        Author::Before => return Err(invalid("Missing author.")),
        Author::Developer => ("developer", None, None, None),
        Author::Agent { id, name, version } => ("agent", Some(id), Some(name), Some(version)),
    };
    db.execute("INSERT INTO write_history(project,execution,author_kind,agent_id,agent_name,agent_version,path,
        before_blob,before_hash,after_blob,after_hash,state,written_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'prepared',?12)",
        params![p,a.execution,kind,id,name,version,path,before.map(str::as_bytes),before.map(hash),after.map(str::as_bytes),after.map(hash),PersistenceService::now_iso()])?;
    Ok(db.last_insert_rowid())
}
pub(super) fn complete_write(
    db: &Connection,
    id: i64,
    result: &Result<(), Error>,
) -> Result<(), Error> {
    // Atomic replacement failed before the new bytes became visible.
    if result.as_ref().is_err_and(crate::host::disk::full_failure) {
        db.execute(
            "UPDATE write_history SET state='aborted' WHERE seq=?1",
            [id],
        )?;
        return Ok(());
    }
    complete(db, id, result.is_ok())
}
pub(super) fn complete(db: &Connection, id: i64, applied: bool) -> Result<(), Error> {
    db.execute(
        "UPDATE write_history SET state=?2 WHERE seq=?1",
        params![id, if applied { "applied" } else { "unknown" }],
    )?;
    Ok(())
}
fn records(db: &Connection, p: &str, e: &str) -> Result<Vec<Record>, Error> {
    Ok(db.prepare("SELECT seq,author_kind,agent_id,agent_name,agent_version,path,CAST(before_blob AS TEXT),before_hash,CAST(after_blob AS TEXT),after_hash,written_at,state
        FROM write_history WHERE project=?1 AND execution=?2 AND state<>'aborted' ORDER BY seq")?.query_map([p,e],|r|{
        let author=if r.get::<_,String>(1)?=="developer"{Author::Developer}else{Author::Agent{id:r.get(2)?,name:r.get(3)?,version:r.get(4)?}};
        Ok(Record{seq:r.get(0)?,writer:Actor{execution:e.into(),author},path:r.get(5)?,before:r.get(6)?,before_hash:r.get(7)?,after:r.get(8)?,after_hash:r.get(9)?,at:r.get(10)?,applied:r.get::<_,String>(11)?=="applied"})
    })?.collect::<Result<_,_>>()?)
}
fn classify(verified: bool, disk: Option<&Option<String>>, after: &Option<String>) -> Rollback {
    if verified && disk == Some(after) {
        Rollback::KnownRollback
    } else {
        Rollback::Unknown
    }
}
fn annotate(rows: &[Record]) -> Option<Vec<Author>> {
    let mut old = rows.first()?.before.as_deref().unwrap_or("");
    let mut authors = vec![Author::Before; old.split_inclusive('\n').count()];
    for row in rows {
        let before = row.before.as_deref().unwrap_or("");
        if old != before || !row.applied {
            return None;
        }
        let after = row.after.as_deref().unwrap_or("");
        authors = line_authors(before, after, &authors, row.writer.author.clone())?;
        old = after;
    }
    Some(authors)
}
fn preview(db: &Connection, p: &str, e: &str) -> Result<Preview, Error> {
    let root = root(db, p)?;
    let mut grouped = BTreeMap::<String, Vec<Record>>::new();
    for row in records(db, p, e)? {
        grouped
            .entry(ownership::key(&row.path))
            .or_default()
            .push(row);
    }
    let mut files = vec![];
    for rows in grouped.values() {
        let first = &rows[0];
        let last = &rows[rows.len() - 1];
        let path = last.path.clone();
        let before = first.before.clone();
        let after = last.after.clone();
        let disk = current(&root, &path).ok();
        let latest = db.query_row(
            "SELECT max(seq) FROM write_history WHERE project=?1 AND path=?2 COLLATE NOCASE AND state<>'aborted'",
            [p, path.as_str()],
            |r| r.get::<_, i64>(0),
        )?;
        let verified=latest==last.seq&&rows.iter().all(|r|r.writer.author!=Author::Developer&&r.applied&&r.before.as_deref().map(hash)==r.before_hash&&r.after.as_deref().map(hash)==r.after_hash)
            &&rows.windows(2).all(|pair|pair[0].after==pair[1].before)
            && !db.query_row("SELECT EXISTS(SELECT 1 FROM write_owners WHERE project=?1 AND path_key=?2 AND execution<>?3 AND execution<>('undo-'||?3))",params![p,ownership::key(&path),e],|r|r.get::<_,bool>(0))?;
        let rollback = classify(verified, disk.as_ref(), &after);
        let diff = unified(
            before.as_deref().unwrap_or(""),
            after.as_deref().unwrap_or(""),
            128 * 1024,
        );
        files.push(FileDiff {
            path,
            before,
            after,
            authors: annotate(rows),
            diff,
            rollback,
            last: last.seq,
            disk: disk.map(|v| v.as_deref().map(hash)),
            latest,
        });
    }
    Ok(Preview {
        head: crate::git_tool::base::head(&root)?,
        project: p.into(),
        execution: e.into(),
        owned: ownership::owned(db, p, e)?,
        question: String::new(),
        files,
    })
}
/// One file an execution changed: the text before its first write, the text after its last one
/// and who wrote each line of it last (`N122`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionFile {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
    /// One author for each line of `after`; `None` when the record cannot tell.
    pub authors: Option<Vec<Author>>,
}

fn revalidate(db: &Connection, old: &Preview) -> Result<(), Error> {
    let mut new = preview(db, &old.project, &old.execution)?;
    new.question = old.question.clone();
    if &new != old {
        return Err(invalid(format!(
            "The execution changed. Inspect its new state before confirming again.\n{}",
            new.review_text()
        )));
    }
    let running: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM write_commands WHERE project=?1 AND execution=?2)",
        [&old.project, &old.execution],
        |r| r.get(0),
    )?;
    if running {
        return Err(invalid("Stop the editing command first."));
    }
    Ok(())
}
impl PersistenceService {
    pub fn write_history(&self, p: &str, e: &str) -> Result<Vec<Record>, Error> {
        records(&*self.connection()?, p, e)
    }
    /// What an execution changed, from its record of writes. A file that ended as it began is
    /// left out.
    pub fn execution_changes(&self, p: &str, e: &str) -> Result<Vec<ExecutionFile>, Error> {
        let mut grouped = BTreeMap::<String, Vec<Record>>::new();
        for row in records(&*self.connection()?, p, e)? {
            grouped
                .entry(ownership::key(&row.path))
                .or_default()
                .push(row);
        }
        Ok(grouped
            .into_values()
            .filter_map(|rows| {
                let (first, last) = (rows.first()?, rows.last()?);
                (first.before != last.after).then(|| ExecutionFile {
                    path: last.path.replace('\\', "/"),
                    before: first.before.clone(),
                    after: last.after.clone(),
                    authors: annotate(&rows),
                })
            })
            .collect())
    }
    pub fn preview_undo(&self, p: &str, e: &str) -> Result<Preview, Error> {
        preview(&*self.connection()?, p, e)
    }
    /// The caller explicitly confirms the reviewed snapshot. Even a proven
    /// exit cannot retire a checkpoint on its own.
    pub fn release_prompt(&self, p: &str, e: &str, state: Liveness) -> Result<Preview, Error> {
        let mut out = self.preview_undo(p, e)?;
        let status = match state {
            Liveness::Unknown => "is not responding",
            Liveness::Alive => "is running",
            Liveness::ProvenDead => "has exited",
        };
        out.question = format!(
            "Execution {e} {status}. Release ownership of {}?",
            out.owned.join(", ")
        );
        Ok(out)
    }
    pub fn confirm_release(&self, old: &Preview) -> Result<(), Error> {
        if old.question.is_empty() {
            return Err(invalid("Review the release prompt first."));
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        revalidate(&tx, old)?;
        ownership::end(&tx, &old.project, &old.execution, true)?;
        Ok(tx.commit()?)
    }
    pub fn undo_writes(&self, old: &Preview) -> Result<(), Error> {
        if !old.question.is_empty() || !old.owned.is_empty() {
            return Err(invalid(
                "Finish the execution and inspect its rollback first.",
            ));
        }
        let p = &old.project;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        revalidate(&tx, old)?;
        let root = root(&tx, p)?;
        let actor = Actor::developer(&format!("undo-{}", old.execution));
        self.check_writer_available(&tx, p, &actor)?;
        let changes: Vec<_> = old
            .files
            .iter()
            .filter(|f| f.rollback == Rollback::KnownRollback)
            .collect();
        if changes.is_empty() {
            return Err(invalid("No verified changes to undo."));
        }
        let paths = changes.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
        if ownership::claim(&tx, p, &actor.execution, &paths)? != Outcome::Applied {
            return Err(invalid("Files are in use."));
        }
        let mut result = Ok(());
        for file in changes {
            let before = file.after.as_deref();
            let after = file.before.as_deref();
            let seq = prepare(&tx, p, &actor, &file.path, before, after)?;
            result = apply(&root, &file.path, before, after);
            complete_write(&tx, seq, &result)?;
            if result.is_err() {
                break;
            }
        }
        if result.as_ref().is_err_and(crate::host::disk::full_failure) {
            self.pause_volume(&tx, &root, p, &actor.execution)?;
        } else {
            ownership::end(&tx, p, &actor.execution, true)?;
        }
        tx.commit()?;
        result
    }
}
/// A developer save of a project file that is not the editor's `.md`/`.txt` path: a pipeline
/// definition (`F28 3A`). The replacement is atomic and only lands on the bytes the developer
/// read; it is journaled into an execution's diff when that execution owns the path, exactly
/// like an editor save.
impl PersistenceService {
    pub(crate) fn write_developer_file(
        &self,
        project: &str,
        relative: &str,
        before: Option<&str>,
        after: Option<&str>,
    ) -> Result<(), Error> {
        if self.host().closing() {
            return Err(invalid("The app is closing."));
        }
        if let Some(text) = after {
            super::validate_text(text)?;
        }
        let relative = crate::orchestration::RelativeSourcePath::new(relative)
            .map_err(|_| invalid("Invalid path."))?
            .as_str()
            .to_owned();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let root = root(&tx, project)?;
        let held: Option<String> = rusqlite::OptionalExtension::optional(tx.query_row(
            "SELECT execution FROM write_owners WHERE project=?1 AND path_key=?2",
            params![project, ownership::key(&relative)],
            |r| r.get(0),
        ))?;
        let journal = match &held {
            Some(execution) => Some(prepare(
                &tx,
                project,
                &Actor::developer(execution),
                &relative,
                before,
                after,
            )?),
            None => None,
        };
        let result = apply(&root, &relative, before, after);
        if let Some(seq) = journal {
            complete(&tx, seq, result.is_ok())?;
        }
        if result.is_ok() {
            crate::persistence_service::pipeline_loops::note_developer_save(
                &tx,
                project,
                &relative,
                after.map(str::as_bytes),
                &PersistenceService::now_iso(),
            )?;
        }
        tx.commit()?;
        result
    }
}

/// A save from the application editor is part of a live execution's diff
/// only while that execution owns the path. Ordinary editor saves keep their
/// existing revision and path policy and are never copied into agent history.
impl PersistenceService {
    pub fn save_workspace_edit(
        &self,
        folder: &Path,
        request: crate::workspace_service::WriteWorkspaceFileAtomicRequest,
    ) -> Result<
        crate::workspace_service::WriteWorkspaceFileAtomicResponse,
        crate::workspace_service::WorkspaceServiceError,
    > {
        use crate::workspace_service::{WorkspaceServiceError as W, write_workspace_file_atomic};
        let io = |e: Error| W::Io(std::io::Error::other(e.to_string()));
        if self.host().closing() {
            return Err(W::Io(std::io::Error::other("The app is closing.")));
        }
        let mut db = self.connection().map_err(io)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::from)
            .map_err(io)?;
        let path = request.relative_path.replace('\\', "/");
        let canonical = folder.canonicalize().map_err(W::Io)?;
        let candidates=tx.prepare("SELECT w.project,w.execution,p.workspace_path FROM write_owners w JOIN projects p ON p.id=w.project WHERE w.path_key=?1")
            .map_err(Error::from).map_err(io)?.query_map([ownership::key(&path)],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))
            .map_err(Error::from).map_err(io)?.collect::<Result<Vec<_>,_>>().map_err(Error::from).map_err(io)?;
        let held = candidates
            .into_iter()
            .find(|(_, _, root)| Path::new(root).canonicalize().is_ok_and(|r| r == canonical));
        let mut journal = None;
        if let Some((project, execution, _)) = held {
            let actor = Actor::developer(&execution);
            // Ownership attributes this edit. The editor's revision check
            // protects the bytes even while the owning pipeline is parked.
            let before = current(folder, &path).map_err(io)?;
            journal = Some(
                prepare(
                    &tx,
                    &project,
                    &actor,
                    &path,
                    before.as_deref(),
                    Some(&request.content),
                )
                .map_err(io)?,
            );
        }
        let content = request.content.clone();
        let result = write_workspace_file_atomic(folder, request)?;
        if let Some(seq) = journal {
            complete(&tx, seq, true).map_err(io)?;
        }
        // A save during a guarded round is the developer's, not the round's (`N216`).
        let guarded: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pipeline_round_guards)",
                [],
                |row| row.get(0),
            )
            .map_err(Error::from)
            .map_err(io)?;
        if guarded {
            let projects = tx
                .prepare("SELECT id, workspace_path FROM projects")
                .map_err(Error::from)
                .map_err(io)?
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(Error::from)
                .map_err(io)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(Error::from)
                .map_err(io)?;
            for (project, root) in projects {
                if Path::new(&root)
                    .canonicalize()
                    .is_ok_and(|r| r == canonical)
                {
                    crate::persistence_service::pipeline_loops::note_developer_save(
                        &tx,
                        &project,
                        &path,
                        Some(content.as_bytes()),
                        &PersistenceService::now_iso(),
                    )
                    .map_err(io)?;
                }
            }
        }
        tx.commit().map_err(Error::from).map_err(io)?;
        Ok(result)
    }
}

impl Preview {
    pub fn can_undo(&self) -> bool {
        self.owned.is_empty()
            && self.question.is_empty()
            && self
                .files
                .iter()
                .any(|f| f.rollback == Rollback::KnownRollback)
    }
    pub fn review_text(&self) -> String {
        let mut text = String::new();
        for f in &self.files {
            let status = if f.rollback == Rollback::KnownRollback {
                "Reversible"
            } else {
                "Unknown"
            };
            let diff = match &f.diff {
                LineDiff::Identical => "Unchanged",
                LineDiff::TooLarge => "Diff exceeds the display limit",
                LineDiff::Unified { text, .. } => text.as_str(),
            };
            let version = match &f.disk {
                Some(Some(hash)) => hash.as_str(),
                Some(None) => "absent",
                None => "unknown",
            };
            text.push_str(&format!(
                "{} · {status}\nCurrent version {version}\n{diff}\n",
                f.path
            ));
        }
        text
    }
}
impl PersistenceService {
    pub fn preview_cancelled_writes(&self, execution: &str) -> Result<Option<Preview>, Error> {
        use rusqlite::OptionalExtension;
        let db = self.connection()?;
        let p: Option<String> = db
            .query_row(
                "SELECT project_id FROM pulsations WHERE id=?1",
                [execution],
                |r| r.get(0),
            )
            .optional()?;
        let Some(p) = p else {
            return Ok(None);
        };
        let result = preview(&db, &p, execution)?;
        Ok((!result.files.is_empty()).then_some(result))
    }
    pub fn owner_liveness(&self, p: &str, e: &str) -> Result<Liveness, Error> {
        let db = self.connection()?;
        let (ended,active):(bool,bool)=db.query_row("SELECT EXISTS(SELECT 1 FROM retired_writers WHERE project=?1 AND execution=?2),EXISTS(SELECT 1 FROM write_commands WHERE project=?1 AND execution=?2)",[p,e],|r|Ok((r.get(0)?,r.get(1)?)))?;
        // A durable running marker is not a heartbeat.
        Ok(Liveness::owner(
            self.host().execution_in_use(e),
            ended && !active,
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn known_rollback() {
        assert_eq!(classify(true, Some(&None), &None), Rollback::KnownRollback);
    }
    #[test]
    fn unknown_rollback() {
        assert_eq!(classify(false, Some(&None), &None), Rollback::Unknown);
        assert_eq!(classify(true, None, &None), Rollback::Unknown);
        assert_eq!(
            classify(true, Some(&Some("edited".into())), &None),
            Rollback::Unknown
        );
    }
    #[test]
    fn alternating_authors() {
        let a = Actor::agent("a", "id", "Author", "v2");
        let d = Actor::developer("a");
        let row = |writer: Actor, before: &str, after: &str| Record {
            seq: 1,
            writer,
            path: "one".into(),
            before: Some(before.into()),
            after: Some(after.into()),
            before_hash: None,
            after_hash: None,
            at: String::new(),
            applied: true,
        };
        let rows = [
            row(a.clone(), "old\n", "old\na\nb\n"),
            row(d, "old\na\nb\n", "old\na\nhuman\n"),
            row(a.clone(), "old\na\nhuman\n", "old\na\nhuman\nend\n"),
        ];
        assert_eq!(
            annotate(&rows).unwrap(),
            [
                Author::Before,
                a.author.clone(),
                Author::Developer,
                a.author
            ]
        );
    }
}
