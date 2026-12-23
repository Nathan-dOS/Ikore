//! Host-only, content-checked retirement. Nothing under a project is an
//! automatic cleanup candidate. Build cleanup is a separate, approved command.
#[cfg(test)]
use super::disk::GB;
use crate::file_digest as digest;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Default)]
pub(super) struct State {
    pub(super) busy: BTreeSet<String>,
    leases: HashMap<PathBuf, usize>,
}

fn invalid(s: &str) -> Error {
    Error::Validation(s.into())
}
fn checked(root: &Path, relative: &Path) -> Result<PathBuf, Error> {
    let mut current = root.to_owned();
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(invalid("Invalid cleanup path."));
        };
        current.push(name);
        if let Ok(m) = fs::symlink_metadata(&current) {
            if m.is_symlink() {
                return Err(invalid("Cleanup cannot follow links."));
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 {
                    return Err(invalid("Cleanup cannot enter a reparse point."));
                }
            }
        }
    }
    Ok(current)
}

mod cache;

pub struct CacheUse<'a> {
    host: &'a super::Host,
    path: PathBuf,
}
impl Drop for CacheUse<'_> {
    fn drop(&mut self) {
        let mut state = self
            .host
            .cleanup
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(count) = state.leases.get_mut(&self.path) {
            *count -= 1;
            if *count == 0 {
                state.leases.remove(&self.path);
            }
        }
    }
}

/// `'static` cache directory lease owned by long-lived background workers (such as live terminal
/// recording sessions in `TerminalService::run_process_inner`, `G9`).
pub(crate) struct OwnedCacheUse {
    host: std::sync::Arc<super::Host>,
    path: PathBuf,
}

impl OwnedCacheUse {
    pub(crate) fn acquire(host: std::sync::Arc<super::Host>, path: &Path) -> Self {
        let mut state = host
            .cleanup
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *state.leases.entry(path.to_owned()).or_default() += 1;
        drop(state);
        Self {
            host,
            path: path.to_owned(),
        }
    }
}

impl Drop for OwnedCacheUse {
    fn drop(&mut self) {
        let mut state = self
            .host
            .cleanup
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(count) = state.leases.get_mut(&self.path) {
            *count -= 1;
            if *count == 0 {
                state.leases.remove(&self.path);
            }
        }
    }
}

pub(crate) fn evict_cache_for_host(
    host: &super::Host,
    db: &rusqlite::Connection,
    base: &Path,
    limit: u64,
) -> Result<(), Error> {
    cache::evict_cache_for_host(host, db, base, limit)
}

pub(crate) fn record_owned_cache_in_db(
    db: &rusqlite::Connection,
    base: &Path,
    now_micros: i64,
    project: &str,
    pipeline: &str,
    run: &str,
    dir: &Path,
) -> Result<(), Error> {
    let root = base.join("stage_candidates");
    if !dir.starts_with(root.join("cache")) {
        return Err(invalid("Unexpected host output directory."));
    }
    let key = cache::cache_key(base, dir)?;
    db.execute(
        "INSERT OR REPLACE INTO host_owned_files VALUES(?1,?2,?3,?4,'cache','',0,?5)",
        params![key.to_string_lossy(), project, pipeline, run, now_micros],
    )?;
    Ok(())
}

/// Executions older than this are offered for deletion (`I17`).
pub const HISTORY_OFFER_DAYS: u32 = 90;

/// Finished pulsations older than 90 days that nothing else still needs.
const OLD_PULSATIONS: &str = "SELECT id FROM pulsations p
    WHERE p.status IN ('done','failed') AND julianday(p.updated_at) < julianday('now','-90 days')
      AND NOT EXISTS(SELECT 1 FROM project_pipeline_state s WHERE s.active_pulsation_id = p.id)
      AND NOT EXISTS(SELECT 1 FROM work_tasks t
                     WHERE t.completed_pulsation_id = p.id OR t.active_pulsation_id = p.id)
      AND NOT EXISTS(SELECT 1 FROM artifact_publications a WHERE a.pulsation_id = p.id)
      AND NOT EXISTS(SELECT 1 FROM base_reconciliations b WHERE b.resumed_pulsation_id = p.id)
      AND NOT EXISTS(SELECT 1 FROM learning_runs l WHERE l.pulsation_id = p.id)
      AND NOT EXISTS(SELECT 1 FROM integration_learning_intents i WHERE i.pulsation_id = p.id)
      AND NOT EXISTS(SELECT 1 FROM pulsation_preparation q
                     WHERE q.predecessor_id = p.id AND q.pulsation_id <> p.id)";
const OLD_CUSTOM_RUNS: &str = "SELECT id FROM custom_pipeline_runs
    WHERE finished_at IS NOT NULL AND julianday(finished_at) < julianday('now','-90 days')";
/// The Forge, the project's base and a repair still to be decided keep theirs.
const OLD_EXECUTIONS: &str = "SELECT id FROM pipeline_executions e
    WHERE e.status IN ('completed','failed','cancelled','interrupted')
      AND e.finished_at IS NOT NULL AND julianday(e.finished_at) < julianday('now','-90 days')
      AND NOT EXISTS(SELECT 1 FROM forge_creations f WHERE f.execution_id = e.id)
      AND NOT EXISTS(SELECT 1 FROM forge_rupture_runs r WHERE r.run_id = e.id)
      AND NOT EXISTS(SELECT 1 FROM pipeline_node_runs n WHERE n.execution_id = e.id AND (
            EXISTS(SELECT 1 FROM forge_creation_plan_reviews v WHERE v.node_run_id = n.id)
            OR EXISTS(SELECT 1 FROM forge_corrective_assessments c WHERE c.node_run_id = n.id)))
      AND NOT EXISTS(SELECT 1 FROM star_repair_approvals a
                     WHERE a.execution_id = e.id AND a.state IN ('waiting','deciding'))
      AND NOT EXISTS(SELECT 1 FROM star_repair_items i
                     WHERE i.execution_id = e.id AND i.state IN ('pending','in_round','parked'))
      AND NOT EXISTS(SELECT 1 FROM project_charge_batches b WHERE b.execution_id = e.id)
      AND NOT EXISTS(SELECT 1 FROM project_charge_steps s WHERE s.execution_id = e.id)
      AND NOT EXISTS(SELECT 1 FROM project_charge_summaries m WHERE m.execution_id = e.id)
      AND NOT EXISTS(SELECT 1 FROM architecture_portraits t WHERE t.execution_id = e.id)";

/// One execution and its records. `engine` is 0 for a pulsation, 1 for a custom run and 2 for
/// a pipeline execution.
fn delete_run(db: &rusqlite::Connection, run: &str, engine: i64) -> rusqlite::Result<()> {
    let mut statements = vec![
        "DELETE FROM execution_timeline_events WHERE execution_id = ?1",
        "DELETE FROM quota_wait_states WHERE execution_id = ?1",
    ];
    statements.extend_from_slice(match engine {
        0 => &[
            "DELETE FROM specification_conversations WHERE pulsation_id = ?1",
            "DELETE FROM specification_question_sets WHERE pulsation_id = ?1",
            "DELETE FROM pulsation_description_revisions WHERE pulsation_id = ?1",
            "DELETE FROM stage_acceptances WHERE stage_execution_id IN
               (SELECT id FROM stage_executions WHERE pulsation_id = ?1)",
            "DELETE FROM pulsations WHERE id = ?1",
        ],
        1 => &["DELETE FROM custom_pipeline_runs WHERE id = ?1"],
        _ => &["DELETE FROM pipeline_executions WHERE id = ?1"],
    });
    for statement in statements {
        db.execute(statement, [run])?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryOffer {
    pub bytes: u64,
    pub older_than_days: u32,
    pub eligible: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recipe {
    pub directory: String,
    pub executable: PathBuf,
    pub args: Vec<String>,
}

impl Recipe {
    fn declaration(&self) -> crate::toolbox::approval::Declaration {
        crate::toolbox::approval::Declaration {
            kind: crate::toolbox::approval::Kind::Cleanup,
            command: ikore_contracts::pipeline_file::AllowedCommandV1 {
                executable: self.executable.to_string_lossy().into_owned(),
                args: self.args.clone(),
            },
        }
    }
    pub fn suggestion(language: &str) -> Option<&'static str> {
        match language.to_ascii_lowercase().as_str() {
            "rust" => Some("Remove only target/debug/incremental and target/debug/deps"),
            "typescript" | "javascript" => Some("Remove the generated dist directory"),
            "python" => Some("Remove __pycache__ directories"),
            "java" => Some("Remove build output with the project's clean task"),
            _ => None,
        }
    }
    fn validate(&self, root: &Path) -> Result<(), Error> {
        if !matches!(
            self.directory.as_str(),
            "target" | "build" | "dist" | "node_modules" | "__pycache__"
        ) {
            return Err(invalid("Declare a build folder."));
        }
        checked(root, Path::new(&self.directory))?;
        let exe = &self.executable;
        if !exe.is_absolute()
            || !exe.is_file()
            || exe.canonicalize()?.starts_with(root.canonicalize()?)
        {
            return Err(invalid(
                "Select an absolute executable outside the workspace.",
            ));
        }
        let ext = exe
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let stem = exe
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "cmd" | "bat" | "ps1")
            || matches!(stem.as_str(), "cmd" | "powershell" | "pwsh" | "bash" | "sh")
            || self
                .args
                .iter()
                .any(|a| a.contains(['|', '>', '<', '\0', '\r', '\n']))
        {
            return Err(invalid("Project cleanup must be a direct command."));
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    Developer,
    CleanupPipeline,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    Panel,
    Alert,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildReport {
    pub directory: String,
    pub bytes: u64,
    pub weekly_growth: Option<i64>,
    pub offer: bool,
}

struct ProjectUse<'a> {
    service: &'a PersistenceService,
    project: String,
}
impl Drop for ProjectUse<'_> {
    fn drop(&mut self) {
        self.service
            .host()
            .cleanup
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .busy
            .remove(&self.project);
        self.service.wake_scheduler();
    }
}

impl PersistenceService {
    fn data_root(&self) -> Result<&Path, Error> {
        self.database_path()
            .parent()
            .ok_or_else(|| invalid("Missing data root."))
    }
    pub(crate) fn build_root(&self, project: &str) -> Result<PathBuf, Error> {
        Ok(PathBuf::from(self.connection()?.query_row(
            "SELECT workspace_path FROM projects WHERE id=?1 AND is_archived=0",
            [project],
            |r| r.get::<_, String>(0),
        )?))
    }
    pub(crate) fn cache_use(&self, path: &Path) -> CacheUse<'_> {
        let mut state = self
            .host()
            .cleanup
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *state.leases.entry(path.to_owned()).or_default() += 1;
        CacheUse {
            host: self.host(),
            path: path.to_owned(),
        }
    }

    pub(crate) async fn track_cache(
        &self,
        environment: &[(String, String)],
    ) -> Option<CacheUse<'_>> {
        let dir = PathBuf::from(&environment.iter().find(|(k, _)| k == "CARGO_TARGET_DIR")?.1);
        let base = self.data_root().ok()?;
        if !dir.starts_with(base.join("stage_candidates/cache")) {
            return None;
        }
        Some(self.cache_use(&dir))
    }

    pub(crate) async fn finish_cache(
        &self,
        tracking: Option<CacheUse<'_>>,
        project: &str,
        pulse: &str,
    ) {
        let Some(lease) = tracking else {
            return;
        };
        let service = self.clone();
        let dir = lease.path.clone();
        let project = project.to_owned();
        let pulse = pulse.to_owned();
        let result = tokio::task::spawn_blocking(move || {
            service.record_owned(
                &project,
                "pulsation",
                &pulse,
                true,
                &dir,
                std::iter::empty(),
            )
        })
        .await;
        if let Ok(Err(error)) = result {
            eprintln!("Cache accounting deferred: {error}");
        }
        drop(lease);
    }

    // Only the materializer's manifest and a host-issued cache destination
    // can register files. No public command accepts an arbitrary deletion path.
    pub(crate) fn record_owned(
        &self,
        project: &str,
        pipeline: &str,
        run: &str,
        cache: bool,
        dir: &Path,
        files: impl IntoIterator<Item = PathBuf>,
    ) -> Result<(), Error> {
        let base = self.data_root()?;
        let root = base.join("stage_candidates");
        if !dir.starts_with(&root) || cache != dir.starts_with(root.join("cache")) {
            return Err(invalid("Unexpected host output directory."));
        }
        if cache {
            let key = cache::cache_key(base, dir)?;
            self.connection()?.execute(
                "INSERT OR REPLACE INTO host_owned_files VALUES(?1,?2,?3,?4,'cache','',0,?5)",
                params![
                    key.to_string_lossy(),
                    project,
                    pipeline,
                    run,
                    self.clock.now().timestamp_micros()
                ],
            )?;
            return Ok(());
        }
        let mut entries = vec![];
        for path in files {
            if !path.starts_with(dir) {
                return Err(invalid("Output escapes the execution folder."));
            }
            let relative = path
                .strip_prefix(base)
                .map_err(|_| invalid("Invalid managed path."))?;
            let path = checked(base, relative)?;
            if !path.is_file() {
                continue;
            }
            let Some(key) = relative.to_str() else {
                continue;
            };
            entries.push((key.to_owned(), digest(&path)?, path.metadata()?.len()));
        }
        if entries.is_empty() {
            return Ok(());
        }
        let mut db = self.connection()?;
        let tx = db.transaction()?;
        let now = chrono::Utc::now().timestamp_micros();
        for (key, hash, len) in entries {
            tx.execute(
                "INSERT OR REPLACE INTO host_owned_files VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![key, project, pipeline, run, "temp", hash, len, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn retire_outputs(
        &self,
        project: &str,
        pipeline: &str,
        run: &str,
    ) -> Result<(), Error> {
        let base = self.data_root()?;
        let db = self.connection()?;
        self.evict_cache(&db, base, self.host().limits().cache_bytes)?;
        let rows=db.prepare("SELECT relative_path,execution,sha256 FROM host_owned_files
            WHERE category='temp' AND project_id=?1 AND pipeline=?2 AND execution<>?3
             AND NOT EXISTS(SELECT 1 FROM pulsations WHERE id=execution AND status NOT IN ('done','failed'))
             AND NOT EXISTS(SELECT 1 FROM custom_pipeline_runs WHERE id=execution AND status IN ('running','queued','waiting'))
            ORDER BY last_used,relative_path")?.query_map(params![project,pipeline,run],|r|
                Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for (key, owner, hash) in rows {
            let relative = Path::new(&key);
            if !relative.starts_with("stage_candidates")
                || relative.starts_with("stage_candidates/cache")
            {
                continue;
            }
            let Ok(path) = checked(base, relative) else {
                continue;
            };
            let state = self
                .host()
                .cleanup
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.host().execution_in_use(&owner)
                || state.leases.keys().any(|p| path.starts_with(p))
            {
                continue;
            }
            if path.try_exists()? {
                if crate::git_tool::locks::is_index_lock(&path)
                    || !path.is_file()
                    || digest(&path)? != hash
                {
                    continue;
                }
                fs::remove_file(&path)?;
            }
            drop(state);
            db.execute(
                "DELETE FROM host_owned_files WHERE relative_path=?1 AND sha256=?2",
                params![key, hash],
            )?;
        }
        Ok(())
    }

    /// Enforces the editable `Limits::cache_bytes` budget across `stage_candidates/cache/`
    /// using whole-directory LRU eviction (`N95`, `F17`).
    pub fn enforce_cache_budget(&self) -> Result<(), Error> {
        let base = self.data_root()?;
        let db = self.connection()?;
        self.evict_cache(&db, base, self.host().limits().cache_bytes)
    }

    /// What "delete executions older than 90 days" would take, and the size of the history
    /// (`I17`). The app never deletes history by itself.
    pub fn history_offer(&self) -> Result<HistoryOffer, Error> {
        let db = self.connection()?;
        let eligible = db.query_row(
            &format!(
                "SELECT (SELECT count(*) FROM ({OLD_PULSATIONS}))
                      + (SELECT count(*) FROM ({OLD_CUSTOM_RUNS}))
                      + (SELECT count(*) FROM ({OLD_EXECUTIONS}))"
            ),
            [],
            |r| r.get(0),
        )?;
        let bytes = self.database_path().metadata()?.len()
            + self
                .database_path()
                .with_extension("db-wal")
                .metadata()
                .map(|m| m.len())
                .unwrap_or(0);
        Ok(HistoryOffer {
            bytes,
            eligible,
            older_than_days: HISTORY_OFFER_DAYS,
        })
    }

    /// Deletes what [`Self::history_offer`] counts, in one transaction: finished executions
    /// older than 90 days and their records. What the Forge, the project's base, publication,
    /// learning or a later preparation still points to stays. Returns how many went.
    pub fn delete_old_history(&self) -> Result<u64, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(&format!(
            "CREATE TEMP TABLE old_runs(id TEXT PRIMARY KEY, engine INTEGER NOT NULL);
             INSERT INTO old_runs SELECT id, 0 FROM ({OLD_PULSATIONS});
             INSERT OR IGNORE INTO old_runs SELECT id, 1 FROM ({OLD_CUSTOM_RUNS});
             INSERT OR IGNORE INTO old_runs SELECT id, 2 FROM ({OLD_EXECUTIONS});"
        ))?;
        // Custom runs go first: an old one may point to what an old pulsation emitted.
        let runs = tx
            .prepare("SELECT id, engine FROM old_runs ORDER BY engine = 0, id")?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        tx.execute_batch("DROP TABLE old_runs;")?;
        let mut removed = 0;
        for (run, engine) in runs {
            tx.execute_batch("SAVEPOINT old_run")?;
            match delete_run(&tx, &run, engine) {
                Ok(()) => {
                    tx.execute_batch("RELEASE old_run")?;
                    removed += 1;
                }
                // Something else still points to it: this one stays, the others go.
                Err(rusqlite::Error::SqliteFailure(error, _))
                    if error.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    tx.execute_batch("ROLLBACK TO old_run; RELEASE old_run")?;
                }
                Err(error) => return Err(error.into()),
            }
        }
        tx.commit()?;
        Ok(removed)
    }

    pub fn declare_cleanup(
        &self,
        project: &str,
        mut recipe: Recipe,
        threshold: u64,
    ) -> Result<(), Error> {
        recipe.validate(&self.build_root(project)?)?;
        recipe.executable = recipe.executable.canonicalize()?;
        // This entry point is the developer's local edit. Imports never use it.
        self.save_local_command(project, &recipe.declaration())?;
        let raw = serde_json::to_string(&recipe).map_err(|e| invalid(&e.to_string()))?;
        self.connection()?.execute(
            "INSERT OR REPLACE INTO host_cleanup(project_id,recipe,threshold) VALUES(?1,?2,?3)",
            params![project, raw, threshold],
        )?;
        Ok(())
    }
    pub fn cleanup_recipe(&self, project: &str) -> Result<Option<Recipe>, Error> {
        let raw: Option<String> = self
            .connection()?
            .query_row(
                "SELECT recipe FROM host_cleanup WHERE project_id=?1",
                [project],
                |r| r.get(0),
            )
            .optional()?;
        raw.map(|s| serde_json::from_str(&s).map_err(|e| invalid(&e.to_string())))
            .transpose()
    }
    /// Runs the declared cleanup now, approved by the developer's click.
    pub async fn run_approved_cleanup(
        &self,
        project: &str,
        approved: &Recipe,
    ) -> Result<bool, Error> {
        let stop = tokio_util::sync::CancellationToken::new();
        self.run_cleanup(project, approved, Some(Authority::Developer), &stop)
            .await
    }

    /// The size, in bytes, past which the app offers the project's cleanup (`I18`).
    pub fn cleanup_threshold(&self, project: &str) -> Result<Option<u64>, Error> {
        Ok(self
            .connection()?
            .query_row(
                "SELECT threshold FROM host_cleanup WHERE project_id=?1",
                [project],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn measure_build(&self, project: &str, _reason: Measure) -> Result<BuildReport, Error> {
        let db = self.connection()?;
        let recipe = self
            .cleanup_recipe(project)?
            .ok_or_else(|| invalid("No cleanup command declared."))?;
        let path = checked(&self.build_root(project)?, Path::new(&recipe.directory))?;
        let mut bytes = 0u64;
        if path.try_exists()? {
            for file in walkdir::WalkDir::new(path).follow_links(false) {
                let file = file.map_err(io::Error::other)?;
                if file.file_type().is_file() {
                    bytes = bytes.saturating_add(file.metadata().map_err(io::Error::other)?.len());
                }
            }
        }
        let (threshold, prior, at): (u64, Option<i64>, Option<i64>) = db.query_row(
            "SELECT threshold,measured_bytes,measured_at FROM host_cleanup WHERE project_id=?1",
            [project],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let now = chrono::Utc::now().timestamp();
        let recent = at.is_some_and(|last| now - last <= 7 * 86400);
        if !recent {
            db.execute(
                "UPDATE host_cleanup SET measured_bytes=?2,measured_at=?3 WHERE project_id=?1",
                params![project, bytes, now],
            )?;
        }
        Ok(BuildReport {
            directory: recipe.directory,
            bytes,
            weekly_growth: prior.filter(|_| recent).map(|p| bytes as i64 - p),
            offer: bytes > threshold,
        })
    }

    pub(crate) fn cleaning_project(&self, p: &str) -> bool {
        self.host()
            .cleanup
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .busy
            .contains(p)
    }
    fn acquire_cleanup(&self, project: &str) -> Option<ProjectUse<'_>> {
        let mut state = self
            .host()
            .cleanup
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.host().project_in_use(project) || !state.busy.insert(project.into()) {
            return None;
        }
        Some(ProjectUse {
            service: self,
            project: project.into(),
        })
    }

    /// The trusted caller passes back the exact command that was approved. A
    /// queued request cannot silently pick up a different project declaration.
    pub async fn run_cleanup(
        &self,
        project: &str,
        approved: &Recipe,
        authority: Option<Authority>,
        stop: &tokio_util::sync::CancellationToken,
    ) -> Result<bool, Error> {
        if authority.is_none() {
            return Err(invalid("Project cleanup needs approval."));
        }
        let _guard = loop {
            if self.host().closing() || stop.is_cancelled() {
                return Ok(false);
            }
            if let Some(guard) = self.acquire_cleanup(project)
                && self.cleanup_available(project)?
            {
                break guard;
            }
            tokio::select! {_=stop.cancelled()=>return Ok(false),_=tokio::time::sleep(std::time::Duration::from_millis(250))=>{}}
        };
        let root = self.build_root(project)?;
        if self.cleanup_recipe(project)?.as_ref() != Some(approved) {
            return Err(invalid("Cleanup declaration changed."));
        }
        approved.validate(&root)?;
        Ok(self
            .run_declared(project, &approved.declaration(), None, stop)
            .await?
            .success)
    }
}

#[cfg(test)]
mod tests;
