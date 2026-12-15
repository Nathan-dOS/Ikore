//! Disk admission is separate from an actual out-of-space failure. A warning
//! never takes a running execution's files away.
use super::{Host, Limits};
use crate::persistence_service::{
    CancelPulsationJobsRequest, PersistenceService, PersistenceServiceError as Error,
};
use rusqlite::{Connection, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

pub const GB: u64 = 1_000_000_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Green,
    Yellow,
    Red,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Compile,
}
#[derive(Debug, Clone, Copy)]
pub struct Space {
    pub total: u64,
    pub free: u64,
}
impl Space {
    pub fn level(self, l: Limits) -> Level {
        let low = |pct: u8, min: u64| {
            self.free < min || (self.free as u128) * 100 < (self.total as u128) * (pct as u128)
        };
        if low(l.red_percent, l.red_bytes) {
            Level::Red
        } else if low(l.yellow_percent, l.yellow_bytes) {
            Level::Yellow
        } else {
            Level::Green
        }
    }
}

pub fn full_error(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(112 | 39)) || error.kind() == io::ErrorKind::StorageFull
}
pub fn full_failure(error: &Error) -> bool {
    match error {
        Error::Io(e) => full_error(e),
        Error::Db(e) => e.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull),
        _ => false,
    }
}

#[cfg(windows)]
fn physical(path: &Path) -> io::Result<(String, Space)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumePathNameW};
    let input: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut volume = vec![0u16; 32768];
    let (mut free, mut total) = (0, 0);
    // SAFETY: nul-terminated input and live output buffers for each synchronous call.
    unsafe {
        if GetVolumePathNameW(input.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) == 0
            || GetDiskFreeSpaceExW(input.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let end = volume.iter().position(|&c| c == 0).unwrap_or(volume.len());
    Ok((
        String::from_utf16_lossy(&volume[..end])
            .trim_end_matches('\\')
            .to_uppercase(),
        Space { total, free },
    ))
}

#[cfg(not(windows))]
fn physical(path: &Path) -> io::Result<(String, Space)> {
    use std::os::unix::fs::MetadataExt;
    Ok((
        format!("device {}", path.metadata()?.dev()),
        Space {
            total: fs2::total_space(path)?,
            free: fs2::available_space(path)?,
        },
    ))
}

#[derive(Debug, Clone)]
pub struct DiskAlert {
    pub volume: String,
    pub message: String,
    pub paused: Vec<String>,
}
#[derive(Debug, Clone)]
struct Running {
    project: String,
    volume: String,
    path: PathBuf,
    execution: String,
    writes: bool,
}
#[derive(Default)]
pub(super) struct State {
    running: BTreeMap<String, Running>,
    paused: BTreeMap<String, BTreeMap<String, String>>,
    waiting: BTreeMap<String, (String, String)>,
    warnings: BTreeMap<String, (String, String)>,
    #[cfg(any(test, feature = "test-db-template"))]
    samples: BTreeMap<PathBuf, (String, Space)>,
}

impl State {
    pub(super) fn load(db: &Connection) -> Result<Self, Error> {
        let mut state = Self::default();
        let mut stmt = db.prepare(
            "SELECT volume,execution,project_id FROM host_pauses WHERE reason='disk_full'",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            state
                .paused
                .entry(r.get(0)?)
                .or_default()
                .insert(r.get(1)?, r.get(2)?);
        }
        Ok(state)
    }

    fn admit(
        &mut self,
        execution: &str,
        volume: &str,
        access: Access,
        space: Space,
        limits: Limits,
        forecast: Forecast,
    ) -> bool {
        self.warnings.remove(execution);
        let level = space.level(limits);
        let held = self.paused.contains_key(volume);
        if access != Access::Read
            && (held
                || (level == Level::Red
                    && !forecast.started
                    && !self.running.values().any(|run| run.execution == execution)))
        {
            self.waiting.insert(
                execution.into(),
                (
                    volume.into(),
                    format!(
                        "Disk {volume} has {:.1} GB free. Waiting for space.",
                        space.free as f64 / GB as f64
                    ),
                ),
            );
            return false;
        }
        self.waiting.remove(execution);
        if let Some(used) = forecast.previous.filter(|v| *v > space.free) {
            self.warnings.insert(execution.into(),(volume.into(),format!("Recent runs used up to {:.1} GB. Only {:.1} GB free on {volume}. Space may run out.",used as f64/GB as f64,space.free as f64/GB as f64)));
        } else if level != Level::Green {
            self.warnings.insert(
                execution.into(),
                (
                    volume.into(),
                    format!(
                        "Low disk space on {volume}. {:.1} GB free.",
                        space.free as f64 / GB as f64
                    ),
                ),
            );
        }
        true
    }
    fn pause(&mut self, volume: &str, origin: (&str, &str)) -> BTreeMap<String, String> {
        let affected = self.paused.entry(volume.to_owned()).or_default();
        affected.insert(origin.1.into(), origin.0.into());
        for run in self
            .running
            .values()
            .filter(|r| r.writes && r.volume == volume)
        {
            affected.insert(run.execution.clone(), run.project.clone());
        }
        affected.clone()
    }
}

impl Host {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.disk
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    #[cfg(any(test, feature = "test-db-template"))]
    pub fn simulate_space(&self, path: &Path, volume: &str, space: Space) {
        self.state()
            .samples
            .insert(path.to_owned(), (volume.into(), space));
    }
    fn sample(&self, path: &Path) -> io::Result<(String, Space)> {
        #[cfg(any(test, feature = "test-db-template"))]
        if let Some(sample) = self.state().samples.get(path).cloned() {
            return Ok(sample);
        }
        // Keep normal fixture runs independent of runner disk pressure. The
        // native probe itself is covered on the actual test volume below.
        #[cfg(any(test, feature = "test-db-template"))]
        {
            physical(path).map(|(volume, _)| {
                (
                    volume,
                    Space {
                        total: 400 * GB,
                        free: 200 * GB,
                    },
                )
            })
        }
        #[cfg(not(any(test, feature = "test-db-template")))]
        physical(path)
    }
    pub fn queue_reason(&self, execution: &str) -> Option<String> {
        self.state()
            .waiting
            .get(execution)
            .map(|(_, message)| message.clone())
    }
    pub fn disk_alerts(&self) -> Vec<DiskAlert> {
        let state = self.state();
        let mut alerts = state
            .paused
            .iter()
            .map(|(volume, runs)| DiskAlert {
                volume: volume.clone(),
                message: format!(
                    "Disk full on {volume}. {} execution(s) paused. Free space to continue.",
                    runs.len()
                ),
                paused: runs.keys().cloned().collect(),
            })
            .collect::<Vec<_>>();
        for (volume, message) in state
            .waiting
            .values()
            .chain(state.warnings.values())
            .collect::<BTreeSet<_>>()
        {
            if state.paused.contains_key(volume) {
                continue;
            }
            let count = state.waiting.values().filter(|(v, _)| v == volume).count();
            let message = if count > 0 && message.contains("Waiting for space") {
                format!("{message} {count} execution(s) queued.")
            } else {
                message.clone()
            };
            alerts.push(DiskAlert {
                volume: volume.clone(),
                message,
                paused: vec![],
            });
        }
        alerts
    }
    pub(crate) fn project_in_use(&self, project: &str) -> bool {
        let s = self.state();
        s.running.values().any(|r| r.project == project)
            || s.paused
                .values()
                .any(|p| p.values().any(|id| id == project))
    }
    pub(crate) fn execution_in_use(&self, id: &str) -> bool {
        let s = self.state();
        s.running.values().any(|r| r.execution == id)
            || s.paused.values().any(|p| p.contains_key(id))
    }
    pub(crate) fn paused(&self, execution: &str) -> bool {
        self.state()
            .paused
            .values()
            .any(|runs| runs.contains_key(execution))
    }
}

#[derive(Default)]
struct Forecast {
    previous: Option<u64>,
    started: bool,
}

/// Roll back the in-memory claim whenever a slot cannot be reserved or the
/// surrounding database transaction fails. Cleanup sees the pending claim.
pub(crate) struct Admission<'a> {
    host: &'a Host,
    token: Option<String>,
}
impl Admission<'_> {
    pub(crate) fn committed(mut self) {
        self.token = None;
    }
}
impl Drop for Admission<'_> {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            self.host.state().running.remove(&token);
        }
    }
}
impl PersistenceService {
    pub(crate) fn disk_admission(
        &self,
        db: &rusqlite::Transaction<'_>,
        project: &str,
        pipeline: &str,
        execution: &str,
        access: Access,
        token: &str,
    ) -> Result<Option<Admission<'_>>, Error> {
        if !self.host().can_claim() {
            return Ok(None);
        }
        let path = PathBuf::from(db.query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [project],
            |r| r.get::<_, String>(0),
        )?);
        if access != Access::Read {
            use crate::git_tool::base::{State, pin};
            match pin(db, project, execution, &path)? {
                State::Ready => {}
                State::Stopped(_) => return Ok(None),
                State::BaseChanged => {
                    Self::park_pending_checkout(db, project, execution)?;
                    return Ok(None);
                }
            }
        }
        let (volume, space) = match self.host().sample(&path) {
            Ok(sample) => sample,
            Err(_) => {
                return Ok((!self.host().paused(execution)).then_some(Admission {
                    host: self.host(),
                    token: None,
                }));
            } // Workspace validation diagnoses missing roots.
        };
        let previous:Option<u64>=db.query_row("SELECT max(start_free-end_free) FROM (SELECT start_free,end_free FROM host_disk_usage
        WHERE project_id=?1 AND pipeline=?2 AND volume=?3 AND end_free IS NOT NULL AND execution<>?4 ORDER BY seq DESC LIMIT 3)",
        params![project,pipeline,volume,execution],|r|r.get::<_,Option<i64>>(0))?.map(|v|v.max(0) as u64);
        let started=db.query_row("SELECT EXISTS(SELECT 1 FROM host_disk_usage WHERE project_id=?1 AND execution=?2 AND volume=?3)",params![project,execution,volume],|r|r.get(0))?;
        let limits = self.host().limits();
        let cleanup = self
            .host()
            .cleanup
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cleanup.busy.contains(project) {
            return Ok(None);
        }
        let mut state = self.host().state();
        if !state.admit(
            execution,
            &volume,
            access,
            space,
            limits,
            Forecast { previous, started },
        ) {
            return Ok(None);
        }
        db.execute("INSERT INTO host_disk_usage(project_id,pipeline,execution,volume,start_free) VALUES(?1,?2,?3,?4,?5)
        ON CONFLICT(project_id,execution,volume) DO UPDATE SET end_free=NULL",params![project,pipeline,execution,volume,space.free])?;
        state.running.insert(
            token.into(),
            Running {
                project: project.into(),
                volume,
                path,
                execution: execution.into(),
                writes: access != Access::Read,
            },
        );
        Ok(Some(Admission {
            host: self.host(),
            token: Some(token.into()),
        }))
    }

    pub(crate) fn disk_finished(&self, token: &str) -> Result<(), Error> {
        let run = {
            let mut state = self.host().state();
            let run = state.running.remove(token);
            if let Some(r) = &run {
                state.warnings.remove(&r.execution);
            }
            run
        };
        if let Some(run) = run
            && let Ok((volume, space)) = self.host().sample(&run.path)
            && volume == run.volume
        {
            self.connection()?.execute("UPDATE host_disk_usage SET end_free=?4 WHERE project_id=?1 AND execution=?2 AND volume=?3",
                params![run.project,run.execution,run.volume,space.free])?;
        }
        Ok(())
    }

    pub fn disk_delta(&self, project: &str, execution: &str) -> Result<Option<i64>, Error> {
        Ok(self.connection()?.query_row("SELECT SUM(start_free-end_free) FROM host_disk_usage WHERE project_id=?1 AND execution=?2",params![project,execution],|r|r.get(0))?)
    }

    pub(crate) fn pause_volume(
        &self,
        db: &Connection,
        root: &Path,
        project: &str,
        execution: &str,
    ) -> Result<(), Error> {
        let known = self
            .host()
            .state()
            .running
            .values()
            .find(|run| run.execution == execution && run.path == root)
            .map(|run| run.volume.clone());
        let volume = match known {
            Some(volume) => volume,
            None => self.host().sample(root)?.0,
        };
        let affected = self.host().state().pause(&volume, (project, execution));
        for (id, owner) in affected {
            if let Err(e)=db.execute("INSERT OR IGNORE INTO host_pauses(project_id,execution,reason,volume) VALUES(?1,?2,'disk_full',?3)",params![owner,id,volume]){
                // Keep the in-memory hold and the durable, unapplied outbox when
                // the history itself shares the exhausted volume.
                if e.sqlite_error_code()==Some(rusqlite::ErrorCode::DiskFull){break;}
                return Err(e.into());
            }
        }
        Ok(())
    }
    // Shutdown alone is recoverable. Explicit cancellation must take the same
    // durable path as pressing Stop in the corresponding execution.
    pub(crate) fn cancel_remaining_on_exit(&self) -> Result<(), Error> {
        if !self
            .host()
            .cancel_on_exit
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(());
        }
        let remaining = self
            .host()
            .state()
            .running
            .values()
            .map(|r| (r.execution.clone(), r.project.clone()))
            .collect::<BTreeMap<_, _>>();
        let db = self.connection()?;
        for (execution, project) in remaining {
            if !self.host().paused(&execution) {
                self.stop_execution(&db, &project, &execution)?;
            }
        }
        Ok(())
    }

    fn stop_execution(&self, db: &Connection, project: &str, execution: &str) -> Result<(), Error> {
        let pulse=db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pulsations WHERE project_id=?1 AND id=?2 AND status<>'checkpoint')",
            params![project,execution],|r|r.get::<_,bool>(0)
        )?;
        if pulse {
            self.cancel_pulsation_jobs(CancelPulsationJobsRequest{pulsation_id:execution.into()})?;
        } else if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM custom_pipeline_runs WHERE project_id=?1 AND id=?2 AND finished_at IS NULL)",
            params![project,execution],|r|r.get::<_,bool>(0)
        )? {
            self.cancel_custom_pipeline_run(project,execution)?;
        } else if db.execute(
            "UPDATE jobs SET status='failed',cancellation_reason='user_cancel',cancel_requested_at=?3,finished_at=?3,updated_at=?3
             WHERE job_class='background' AND project_id=?1 AND id=?2 AND status IN ('pending','running','interrupted')",
            params![project,execution,Self::now_iso()]
        )? > 0 {
            self.request_job_cancellation(execution);
        }
        Ok(())
    }

    pub fn resolve_volume(&self, volume: &str, stop: bool) -> Result<(), Error> {
        let Some(runs) = self.host().state().paused.get(volume).cloned() else {
            return Ok(());
        };
        let db = self.connection()?;
        if stop {
            for (execution, project) in runs {
                self.stop_execution(&db, &project, &execution)?;
            }
        }
        db.execute(
            "DELETE FROM host_pauses WHERE volume=?1 AND reason='disk_full'",
            [volume],
        )?;
        {
            let mut state = self.host().state();
            state.paused.remove(volume);
            state.waiting.retain(|_, (v, _)| v != volume);
        }
        self.wake_scheduler();
        Ok(())
    }

    #[cfg(any(test, feature = "test-db-template"))]
    pub fn fixture_disk_start(
        &self,
        project: &str,
        execution: &str,
        access: Access,
    ) -> Result<bool, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction()?;
        let claim = self.disk_admission(&tx, project, "pulse", execution, access, execution)?;
        tx.commit()?;
        Ok(claim.map(Admission::committed).is_some())
    }
    #[cfg(any(test, feature = "test-db-template"))]
    pub fn fixture_disk_finish(&self, execution: &str) -> Result<(), Error> {
        self.disk_finished(execution)
    }
    #[cfg(any(test, feature = "test-db-template"))]
    pub fn fixture_disk_failure(
        &self,
        project: &str,
        execution: &str,
        root: &Path,
        code: i32,
    ) -> Result<(), Error> {
        if full_failure(&Error::Io(io::Error::from_raw_os_error(code))) {
            self.pause_volume(&*self.connection()?, root, project, execution)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_volume_is_queryable() {
        let dir = tempfile::tempdir().unwrap();
        let (name, space) = physical(dir.path()).unwrap();
        assert!(!name.is_empty() && space.total > 0);
        assert!(space.free <= space.total);
    }
    fn sample(gb: u64, total: u64) -> Space {
        Space {
            total: total * GB,
            free: gb * GB,
        }
    }
    #[test]
    fn disk_error_codes() {
        for code in [39, 112] {
            assert!(full_error(&io::Error::from_raw_os_error(code)));
        }
        for code in [5, 32] {
            assert!(!full_error(&io::Error::from_raw_os_error(code)));
        }
    }
    #[test]
    fn yellow_is_advisory() {
        let mut state = State::default();
        let l = Limits::default();
        for space in [sample(49, 100), sample(100, 1000)] {
            assert_eq!(space.level(l), Level::Yellow);
            assert!(state.admit("a", "C:", Access::Write, space, l, Forecast::default()));
            assert!(state.warnings.contains_key("a"));
        }
        assert_eq!(sample(150, 1000).level(l), Level::Green);
        assert_eq!(sample(50, 100).level(l), Level::Green);
    }
    #[test]
    fn red_queues_compilation_at_twelve_gb() {
        let mut state = State::default();
        let l = Limits::default();
        for s in [sample(12, 100), sample(45, 1000)] {
            assert!(!state.admit("a", "C:", Access::Compile, s, l, Forecast::default()));
            assert!(state.waiting["a"].1.contains("Waiting"));
            assert!(!state.admit("b", "C:", Access::Write, s, l, Forecast::default()));
        }
        assert_eq!(sample(15, 300).level(l), Level::Yellow);
    }
    #[test]
    fn read_admitted_on_red() {
        assert!(State::default().admit(
            "read",
            "C:",
            Access::Read,
            sample(12, 100),
            Limits::default(),
            Forecast::default()
        ));
    }
    #[test]
    fn red_does_not_preempt() {
        let mut state = State::default();
        state.running.insert(
            "token".into(),
            Running {
                project: "p".into(),
                path: "root".into(),
                volume: "C:".into(),
                execution: "a".into(),
                writes: true,
            },
        );
        assert!(state.admit(
            "a",
            "C:",
            Access::Write,
            sample(1, 100),
            Limits::default(),
            Forecast::default()
        ));
        assert!(state.paused.is_empty());
    }
    #[test]
    fn limits_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let s = PersistenceService::initialize(dir.path()).unwrap();
        let limits = Limits {
            red_percent: 3,
            prevent_idle_sleep: false,
            ..Limits::default()
        };
        s.update_host_limits(limits).unwrap();
        drop(s);
        assert_eq!(
            PersistenceService::initialize(dir.path())
                .unwrap()
                .host()
                .limits(),
            limits
        );
    }
    #[test]
    fn forecast_never_blocks() {
        let mut s = State::default();
        assert!(s.admit(
            "x",
            "C:",
            Access::Write,
            sample(90, 300),
            Limits::default(),
            Forecast {
                previous: Some(94 * GB),
                started: false
            }
        ));
        assert!(s.warnings["x"].1.contains("94.0 GB"));
    }
    #[test]
    fn resolve_volume() {
        let dir = tempfile::tempdir().unwrap();
        let s = PersistenceService::initialize(dir.path()).unwrap();
        for stop in [true, false] {
            s.host().state().pause("C:", ("p", "run"));
            assert!(s.host().paused("run"));
            s.resolve_volume("C:", stop).unwrap();
            assert!(!s.host().paused("run"));
        }
    }
}
