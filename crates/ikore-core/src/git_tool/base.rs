//! Read-only repository probes for admission, including linked worktrees.
//! Branch and object identity both matter. Two branches can point at one object.
use super::locks;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum State {
    Ready,
    Stopped(String),
    BaseChanged,
}
#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub struct Head {
    pub branch: String,
    pub oid: String,
}
#[derive(Debug)]
pub struct CheckoutSnapshot {
    pub head: Head,
    pub changed: Vec<String>,
    pub index_hash: Option<String>,
    pub owned: BTreeMap<String, Option<String>>,
}

fn optional(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text.trim().to_owned())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
pub(crate) fn head(root: &Path) -> Result<Head, Error> {
    let Some(dir) = locks::directory(root) else {
        return Ok(Head::default());
    };
    let Some(pointer) = optional(&dir.join("HEAD"))? else {
        return Ok(Head::default());
    };
    let Some(name) = pointer.strip_prefix("ref: ") else {
        return Ok(Head {
            branch: "(detached)".into(),
            oid: pointer,
        });
    };
    if !name.starts_with("refs/")
        || name.contains(['\\', ':'])
        || Path::new(name)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(Error::Validation("Invalid symbolic HEAD.".into()));
    }
    let common =
        optional(&dir.join("commondir"))?.map_or_else(|| dir.clone(), |path| dir.join(path));
    let oid = if let Some(oid) = optional(&common.join(name))? {
        oid
    } else {
        optional(&common.join("packed-refs"))?
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once(' '))
            .find_map(|(id, r)| (r == name).then(|| id.to_owned()))
            .unwrap_or_default()
    };
    Ok(Head {
        branch: name.strip_prefix("refs/heads/").unwrap_or(name).into(),
        oid,
    })
}
pub fn operation(dir: &Path) -> Option<(&'static str, PathBuf)> {
    for (marker, label) in [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ] {
        let path = dir.join(marker);
        if path.try_exists().unwrap_or(true) {
            return Some((label, path));
        }
    }
    None
}
pub(crate) fn blocked_operation(root: &Path) -> Option<String> {
    let (name, path) = operation(&locks::directory(root)?)?;
    let text = format!(
        "A {name} is in progress in this project. Finish or abort the {name} in Git, then click Retry."
    );
    locks::report(&path, text.clone(), false);
    Some(text)
}
fn workspace(db: &Connection, p: &str) -> Result<PathBuf, Error> {
    Ok(PathBuf::from(db.query_row(
        "SELECT workspace_path FROM projects WHERE id=?1",
        [p],
        |r| r.get::<_, String>(0),
    )?))
}
pub(crate) fn pin(db: &Connection, p: &str, e: &str, root: &Path) -> Result<State, Error> {
    if let Some(reason) = blocked_operation(root) {
        return Ok(State::Stopped(reason));
    }
    let h = head(root)?;
    db.execute(
        "INSERT OR IGNORE INTO checkout_bases(project,execution,branch,oid) VALUES(?1,?2,?3,?4)",
        params![p, e, h.branch, h.oid],
    )?;
    let changed:bool=db.query_row("SELECT changed OR branch<>?3 OR oid<>?4 FROM checkout_bases WHERE project=?1 AND execution=?2",
        params![p,e,h.branch,h.oid],|r|r.get(0))?;
    if changed {
        db.execute(
            "UPDATE checkout_bases SET changed=1 WHERE project=?1 AND execution=?2",
            [p, e],
        )?;
        Ok(State::BaseChanged)
    } else {
        Ok(State::Ready)
    }
}
/// Called only by an accepted Retry or Resume of a parked writer in its
/// checkpoint transaction. Existing owned paths and write history survive.
pub(crate) fn resume(db: &Connection, p: &str, e: &str) -> Result<(), Error> {
    let root = workspace(db, p)?;
    if let Some(message) = blocked_operation(&root) {
        return Err(Error::Validation(message));
    }
    let h = head(&root)?;
    db.execute(
        "UPDATE checkout_bases SET changed=0,branch=?3,oid=?4 WHERE project=?1 AND execution=?2",
        params![p, e, h.branch, h.oid],
    )?;
    Ok(())
}
pub(crate) fn guard(db: &Connection, p: &str, e: &str) -> Result<(), Error> {
    match pin(db, p, e, &workspace(db, p)?)? {
        State::Ready => Ok(()),
        State::BaseChanged => Err(Error::Validation(
            "base_changed: the checkout changed. Review the new base.".into(),
        )),
        State::Stopped(message) => Err(Error::Validation(message)),
    }
}
pub(crate) fn owners(db: &Connection, p: &str) -> Result<Vec<String>, Error> {
    Ok(db
        .prepare("SELECT DISTINCT execution FROM write_owners WHERE project=?1 ORDER BY execution")?
        .query_map([p], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}

impl PersistenceService {
    pub fn pin_checkout(&self, p: &str, e: &str, writes: bool) -> Result<State, Error> {
        if !writes {
            return Ok(State::Ready);
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = pin(&tx, p, e, &workspace(&tx, p)?)?;
        tx.commit()?;
        Ok(state)
    }
    pub fn checkout_owners(&self, p: &str) -> Result<Vec<String>, Error> {
        owners(&*self.connection()?, p)
    }
    pub fn acknowledge_checkout_commit(
        &self,
        p: &str,
        branch: &str,
        oid: &str,
    ) -> Result<(), Error> {
        let db = self.connection()?;
        let h = head(&workspace(&db, p)?)?;
        if h.branch == branch && h.oid == oid {
            db.execute(
                "UPDATE checkout_bases SET oid=?3 WHERE project=?1 AND branch=?2 AND changed=0",
                params![p, branch, oid],
            )?;
            // A commit made on a new branch only advances pins on that branch.
            drop(db);
            self.observe_checkout_change(p, false)?;
        }
        Ok(())
    }
    pub(crate) fn rescan_workspace_checkout(&self, root: &Path) -> Result<(), Error> {
        let key = root.canonicalize()?;
        let db = self.connection()?;
        let rows = db
            .prepare("SELECT id,workspace_path FROM projects WHERE is_archived=0")?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (project, path) in rows {
            if Path::new(&path).canonicalize().is_ok_and(|p| p == key) {
                self.rescan_checkout(&project)?;
            }
        }
        Ok(())
    }
    pub fn rescan_checkout(&self, p: &str) -> Result<CheckoutSnapshot, Error> {
        self.observe_checkout_change(p, true)
    }
    pub(crate) fn observe_checkout_change(
        &self,
        p: &str,
        pause: bool,
    ) -> Result<CheckoutSnapshot, Error> {
        let mut db = self.connection()?;
        let root = workspace(&db, p)?;
        let head = head(&root)?;
        let index_hash = if let Some(dir) = locks::directory(&root) {
            let index = dir.join("index");
            if index.is_file() {
                Some(crate::file_digest(&index)?)
            } else {
                None
            }
        } else {
            None
        };
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let paths = tx
            .prepare("SELECT path FROM write_owners WHERE project=?1")?
            .query_map([p], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let changed=tx.prepare("SELECT execution FROM checkout_bases WHERE project=?1 AND changed=0 AND (branch<>?2 OR oid<>?3) ORDER BY execution")?
            .query_map(params![p,head.branch,head.oid],|r|r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
        tx.execute(
            "UPDATE checkout_bases SET changed=1 WHERE project=?1 AND (branch<>?2 OR oid<>?3)",
            params![p, head.branch, head.oid],
        )?;
        if blocked_operation(&root).is_none() {
            let pending = tx
                .prepare("SELECT execution FROM checkout_bases WHERE project=?1 AND changed=1")?
                .query_map([p], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for execution in pending {
                Self::park_pending_checkout(&tx, p, &execution)?;
            }
        }
        tx.commit()?;
        let mut owned = BTreeMap::new();
        for rel in paths {
            let hash = crate::orchestration::publication::safe_target(&root, &rel, false)
                .ok()
                .and_then(|path| crate::file_digest(&path).ok());
            owned.insert(rel, hash);
        }
        if pause && !changed.is_empty() {
            self.request_base_changed_pause_for_project(
                p,
                "base_changed: repository HEAD changed",
                "base_changed: repository HEAD changed",
            )?;
        }
        Ok(CheckoutSnapshot {
            head,
            changed,
            index_hash,
            owned,
        })
    }
    pub fn is_host_version(&self, p: &str, path: &str) -> Result<bool, Error> {
        let db = self.connection()?;
        let row:Option<Option<String>>=db.query_row("SELECT after_hash FROM write_history WHERE project=?1 AND path=?2 COLLATE NOCASE AND state='applied' ORDER BY seq DESC LIMIT 1",[p,path],|r|r.get(0)).optional()?;
        let Some(expected) = row else {
            return Ok(false);
        };
        let Ok(file) =
            crate::orchestration::publication::safe_target(&workspace(&db, p)?, path, false)
        else {
            return Ok(false);
        };
        Ok(match expected {
            None => !file.try_exists()?,
            Some(hash) => crate::file_digest(&file).is_ok_and(|value| value == hash),
        })
    }
    /// Legacy outbox records are accepted for projects upgraded from before V88.
    pub fn can_commit_path(&self, p: &str, e: &str, path: &str) -> Result<bool, Error> {
        let db = self.connection()?;
        let path = path.replace('\\', "/");
        let key = path.to_lowercase();
        let other:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM write_owners WHERE project=?1 AND path_key=?2 AND execution<>?3)",params![p,key,e],|r|r.get(0))?;
        if other {
            return Ok(false);
        }
        let latest:Option<(String,String)>=db.query_row("SELECT execution,state FROM write_history WHERE project=?1 AND path=?2 COLLATE NOCASE ORDER BY seq DESC LIMIT 1",params![p,path],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((author, state)) = latest {
            return Ok(author == e && state == "applied");
        }
        Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM artifact_publications WHERE project_id=?1 AND pulsation_id=?2 AND relative_path=?3 COLLATE NOCASE AND state='applied' AND removed_at IS NULL)",params![p,e,path],|r|r.get(0))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn operation_markers() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("REBASE_HEAD"), "transient").unwrap();
        assert!(operation(d.path()).is_none());
        for (marker, label) in [
            ("REVERT_HEAD", "revert"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("rebase-apply", "rebase"),
            ("rebase-merge", "rebase"),
            ("MERGE_HEAD", "merge"),
        ] {
            let path = d.path().join(marker);
            if marker.starts_with("rebase-") {
                fs::create_dir(&path).unwrap();
            } else {
                fs::write(&path, "id").unwrap();
            }
            assert_eq!(operation(d.path()), Some((label, path)));
        }
    }
}
