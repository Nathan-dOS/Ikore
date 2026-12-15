//! The caller holds an IMMEDIATE transaction across each admission decision.
//! Refused requests take no partial leases. The earlier ticket wins each path.
use super::{Error, PersistenceService, invalid};
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Applied,
    Waiting(Vec<String>),
    Paused(Vec<String>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub execution: String,
    pub paths: Vec<String>,
    pub blockers: Vec<String>,
    pub paused: bool,
}
type Graph = BTreeMap<String, Vec<String>>;
fn cycle(graph: &Graph, requester: &str) -> bool {
    let mut seen = BTreeSet::new();
    let mut stack = vec![requester];
    while let Some(node) = stack.pop() {
        if !seen.insert(node) {
            continue;
        }
        for next in graph.get(node).into_iter().flatten() {
            if next == requester {
                return true;
            }
            stack.push(next);
        }
    }
    false
}
pub(super) fn key(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}
fn queue(db: &Connection, p: &str) -> Result<Vec<Waiting>, Error> {
    let mut rows=db.prepare("SELECT execution,paths,blockers,paused FROM write_waiters WHERE project=?1 ORDER BY ticket")?;
    let mut out = vec![];
    let mut cursor = rows.query([p])?;
    while let Some(r) = cursor.next()? {
        out.push(Waiting {
            execution: r.get(0)?,
            paths: serde_json::from_str(&r.get::<_, String>(1)?)
                .map_err(|_| invalid("Invalid path queue"))?,
            blockers: serde_json::from_str(&r.get::<_, String>(2)?)
                .map_err(|_| invalid("Invalid wait graph"))?,
            paused: r.get(3)?,
        });
    }
    Ok(out)
}
pub(super) fn owned(db: &Connection, p: &str, e: &str) -> Result<Vec<String>, Error> {
    Ok(db
        .prepare(
            "SELECT path FROM write_owners WHERE project=?1 AND execution=?2 ORDER BY path_key",
        )?
        .query_map([p, e], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}
pub(crate) fn owners(db: &Connection, p: &str) -> Result<Vec<String>, Error> {
    Ok(db.prepare("SELECT execution FROM write_owners WHERE project=?1 UNION SELECT execution FROM write_waiters WHERE project=?1 ORDER BY execution")?
        .query_map([p],|r|r.get(0))?.collect::<Result<_,_>>()?)
}
pub(super) fn is_active(db: &Connection, p: &str, e: &str) -> Result<bool, Error> {
    let valid: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND is_archived=0)
        AND NOT EXISTS(SELECT 1 FROM retired_writers WHERE project=?1 AND execution=?2)
        AND NOT EXISTS(SELECT 1 FROM project_deletion_journal WHERE project_id=?1)",
        [p, e],
        |r| r.get(0),
    )?;
    Ok(valid && !e.trim().is_empty())
}
pub(super) fn active(db: &Connection, p: &str, e: &str) -> Result<(), Error> {
    if !is_active(db, p, e)? {
        return Err(invalid("Retired execution or inactive project."));
    }
    Ok(())
}
fn graph(db: &Connection, p: &str, queue: &[Waiting]) -> Result<Graph, Error> {
    let held = db
        .prepare("SELECT path_key,execution FROM write_owners WHERE project=?1")?
        .query_map([p], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let mut ahead = BTreeMap::new();
    let mut edges = Graph::new();
    for row in queue.iter().filter(|q| !q.paused) {
        let mut blocked = BTreeSet::new();
        for path in &row.paths {
            let name = key(path);
            if held.get(&name) == Some(&row.execution) {
                continue;
            }
            if let Some(owner) = ahead.get(&name).or_else(|| held.get(&name)) {
                blocked.insert(owner.clone());
            }
            ahead.insert(name, row.execution.clone());
        }
        edges.insert(row.execution.clone(), blocked.into_iter().collect());
    }
    Ok(edges)
}
pub(super) fn claim(db: &Connection, p: &str, e: &str, paths: &[String]) -> Result<Outcome, Error> {
    active(db, p, e)?;
    crate::git_tool::base::guard(db, p, e)?;
    claim_pinned(db, p, e, paths)
}

pub(super) fn claim_pinned(
    db: &Connection,
    p: &str,
    e: &str,
    paths: &[String],
) -> Result<Outcome, Error> {
    let set: BTreeSet<_> = paths.iter().map(|s| key(s)).collect();
    if set.is_empty() || set.len() != paths.len() {
        return Err(invalid("Choose distinct write targets."));
    }
    let mut waiting = queue(db, p)?;
    if let Some(old) = waiting.iter().find(|r| r.execution == e) {
        if old.paused {
            return Ok(Outcome::Paused(old.blockers.clone()));
        }
        if old.paths != paths {
            return Err(invalid("Finish the queued write first."));
        }
    } else {
        waiting.push(Waiting {
            execution: e.into(),
            paths: paths.to_vec(),
            blockers: vec![],
            paused: false,
        });
    }
    let edges = graph(db, p, &waiting)?;
    let blocked = &edges[e];
    if !blocked.is_empty() {
        let pause = cycle(&edges, e);
        db.execute("INSERT INTO write_waiters(project,execution,paths,paused,blockers) VALUES(?1,?2,?3,?4,?5)
          ON CONFLICT(project,execution) DO UPDATE SET paused=excluded.paused,blockers=excluded.blockers",
          params![p,e,serde_json::json!(paths).to_string(),pause,serde_json::json!(blocked).to_string()])?;
        return Ok(if pause {
            Outcome::Paused(blocked.clone())
        } else {
            Outcome::Waiting(blocked.clone())
        });
    }
    db.execute(
        "DELETE FROM write_waiters WHERE project=?1 AND execution=?2",
        [p, e],
    )?;
    for path in paths {
        db.execute("INSERT INTO write_owners(project,path_key,path,execution) VALUES(?1,?2,?3,?4) ON CONFLICT DO NOTHING",params![p,key(path),path,e])?;
    }
    Ok(Outcome::Applied)
}
pub(super) fn end(db: &Connection, p: &str, e: &str, retire: bool) -> Result<(), Error> {
    db.execute(
        "INSERT INTO finish_execution_writes(project,execution) VALUES(?1,?2)",
        [p, e],
    )?;
    if retire {
        db.execute(
            "INSERT OR IGNORE INTO retired_writers(project,execution) VALUES(?1,?2)",
            [p, e],
        )?;
    }
    Ok(())
}
impl PersistenceService {
    pub fn cleanup_available(&self, project: &str) -> Result<bool, Error> {
        Ok(owners(&*self.connection()?, project)?.is_empty())
    }
    pub fn owned_paths(&self, p: &str, e: &str) -> Result<Vec<String>, Error> {
        owned(&*self.connection()?, p, e)
    }
    pub fn write_queue(&self, p: &str) -> Result<Vec<Waiting>, Error> {
        let db = self.connection()?;
        let mut waiting = queue(&db, p)?;
        let mut graph = graph(&db, p, &waiting)?;
        for row in &mut waiting {
            if let Some(blockers) = graph.remove(&row.execution) {
                row.blockers = blockers;
            }
        }
        Ok(waiting)
    }
    /// Explicit cancellation or terminal completion. A checkpoint does not call this.
    pub fn finish_writes(&self, p: &str, e: &str) -> Result<(), Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM write_commands WHERE project=?1 AND execution=?2)",
            [p, e],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(invalid("Stop the editing command first."));
        }
        end(&tx, p, e, true)?;
        Ok(tx.commit()?)
    }
    pub fn resume_writes(&self, p: &str, e: &str) -> Result<(), Error> {
        self.connection()?.execute(
            "DELETE FROM write_waiters WHERE project=?1 AND execution=?2 AND paused=1",
            [p, e],
        )?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_way_cycle() {
        let mut g = Graph::from([("a".into(), vec!["b".into()])]);
        assert!(!cycle(&g, "a"));
        g.insert("b".into(), vec!["a".into()]);
        assert!(cycle(&g, "b"));
    }
    #[test]
    fn three_way_cycle() {
        let g = Graph::from([
            ("a".into(), vec!["b".into()]),
            ("b".into(), vec!["other".into(), "c".into()]),
            ("c".into(), vec!["a".into()]),
        ]);
        assert!(cycle(&g, "c"));
        assert!(!cycle(&g, "other"));
    }
}
