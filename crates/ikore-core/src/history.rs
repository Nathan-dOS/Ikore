//! SQLite admission precedes recovery, checksum reconciliation, migrations and WAL.
use crate::{
    app_names::{DATABASE_FILE_NAME, LEGACY_DATABASE_FILE_NAME},
    persistence_service::{PersistenceService, PersistenceServiceError as Error},
};
mod wal;
use ikore_terminal::history as policy;
pub use ikore_terminal::history::{FORMAT, open_with_flags_for_format, version};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::{
    fs,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub(crate) struct History {
    idle: Mutex<Vec<Connection>>,
    pub(crate) read_only: bool,
    notice: Option<String>,
    quarantine: Option<PathBuf>,
    // Only explicit queries against a newer format with outstanding WAL
    // pages need a private reader. Admission never materializes a snapshot.
    future_wal: bool,
    snapshot: std::sync::OnceLock<tempfile::TempDir>,
}

impl PersistenceService {
    pub fn history_is_read_only(&self) -> bool {
        self.history.read_only
    }
    pub fn history_notice(&self) -> Option<&str> {
        self.history.notice.as_deref()
    }
    pub fn quarantined_history(&self) -> Option<&Path> {
        self.history.quarantine.as_deref()
    }

    /// Probes whether an older build supporting up to `max_format` would admit `dir` read-only (`I21`).
    pub fn history_read_only_for_format(dir: &Path, max_format: i64) -> Result<bool, Error> {
        let (history, _, _) = History::admit_for_format(dir, max_format)?;
        Ok(history.read_only)
    }

    pub fn flush_history(&self) -> Result<(), Error> {
        if self.history_is_read_only() {
            return Ok(());
        }
        let db = self.connection()?;
        db.cache_flush()?;
        let (busy, frames, copied): (i64, i64, i64) =
            db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        if busy != 0 || frames != copied {
            return Err(Error::Retryable("History checkpoint is busy.".into()));
        }
        Ok(())
    }
}

fn damaged(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    ) || matches!(error,rusqlite::Error::SqliteFailure(_,Some(s)) if s.contains("file is not a database") || s.contains("database disk image is malformed"))
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn immutable(path: &Path) -> Result<Connection, Error> {
    let path = std::path::absolute(path)?;
    let raw = path
        .to_str()
        .ok_or_else(|| Error::Validation("Invalid history path".into()))?;
    let path = raw
        .strip_prefix(r"\\?\")
        .unwrap_or(raw)
        .replace('\\', "/")
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    let separator = if path.starts_with('/') { "" } else { "/" };
    Ok(Connection::open_with_flags(
        format!("file:{separator}{path}?immutable=1"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?)
}

impl History {
    fn reader(&self, path: &Path) -> Result<Connection, Error> {
        if !self.future_wal {
            return immutable(path);
        }
        if self.snapshot.get().is_none() {
            let tmp = tempfile::tempdir()?;
            let copy = tmp.path().join(DATABASE_FILE_NAME);
            fs::copy(path, &copy)?;
            fs::copy(sidecar(path, "-wal"), sidecar(&copy, "-wal"))?;
            // A concurrent first reader may have installed its snapshot.
            let _ = self.snapshot.set(tmp);
        }
        let snapshot = self.snapshot.get().expect("installed reader snapshot");
        Ok(Connection::open_with_flags(
            snapshot.path().join(DATABASE_FILE_NAME),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?)
    }

    fn inspect(&mut self, path: &Path, max_format: i64) -> Result<bool, Error> {
        let db = immutable(path)?;
        self.inspect_header(path, &db, max_format)
    }

    fn inspect_header(
        &mut self,
        path: &Path,
        db: &Connection,
        max_format: i64,
    ) -> Result<bool, Error> {
        let wal = sidecar(path, "-wal");
        let dirty = wal.try_exists()? && wal.metadata()?.len() != 0;
        let version = if dirty {
            wal::committed_version(&wal)?
        } else {
            None
        };
        let version = match version {
            Some(version) => version,
            None => policy::version(db)?,
        };
        if version > max_format {
            self.read_only = true;
            self.future_wal = dirty;
            self.notice = Some(
                "This history was created by a newer version of Ikore. Opening read-only.".into(),
            );
            return Ok(false);
        }
        // A hot rollback journal needs normal SQLite recovery first. A clean
        // TRUNCATE leaves no WAL work and only the header was read.
        if !dirty || sidecar(path, "-journal").try_exists()? {
            return Ok(false);
        }
        let recovered = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let result: String = recovered.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        Ok(result != "ok")
    }

    fn quarantine(&mut self, path: &Path, dir: &Path) -> Result<(), Error> {
        let dest = dir.join(format!("quarantine-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dest)?;
        let saved = dest.join(DATABASE_FILE_NAME);
        // Move the primary last. Never overwrite or discard a sidecar.
        let mut moved = Vec::new();
        for suffix in ["-wal", "-shm", "-journal", ""] {
            let from = sidecar(path, suffix);
            let to = sidecar(&saved, suffix);
            if let Err(e) = fs::rename(&from, &to) {
                if e.kind() == std::io::ErrorKind::NotFound && !suffix.is_empty() {
                    continue;
                }
                for (a, b) in moved.into_iter().rev() {
                    fs::rename(b, a)?;
                }
                return Err(e.into());
            }
            moved.push((from, to));
        }
        self.notice = Some(format!(
            "Damaged history preserved in quarantine at {}. A new history was created.",
            saved.display()
        ));
        self.quarantine = Some(saved);
        Ok(())
    }

    pub(crate) fn admit(dir: &Path) -> Result<(Arc<Self>, PathBuf, bool), Error> {
        Self::admit_for_format(dir, FORMAT)
    }

    pub fn admit_for_format(
        dir: &Path,
        max_format: i64,
    ) -> Result<(Arc<Self>, PathBuf, bool), Error> {
        fs::create_dir_all(dir)?;
        let current = dir.join(DATABASE_FILE_NAME);
        let legacy = dir.join(LEGACY_DATABASE_FILE_NAME);
        let path = if !current.try_exists()? && legacy.try_exists()? {
            &legacy
        } else {
            &current
        };
        let mut h = Self::default();
        if path.try_exists()? {
            let corrupt = match h.inspect(path, max_format) {
                Err(Error::Db(e)) if damaged(&e) => true,
                other => other?,
            };
            if h.read_only {
                return Ok((Arc::new(h), path.clone(), false));
            }
            if corrupt {
                h.quarantine(path, dir)?;
            }
        }
        crate::app_names::adopt_legacy_database(dir)?;
        let existed = current.try_exists()? && current.metadata()?.len() > 0;
        Ok((Arc::new(h), current, existed))
    }

    pub(crate) fn lease(self: &Arc<Self>, path: &Path) -> Result<Lease, Error> {
        // Bound only idle handles. Calls may nest (including inside a transaction),
        // so a borrower must never hold the pool mutex while waiting on SQLite.
        let idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop();
        let db = match idle {
            Some(db) => db,
            None if self.read_only => self.reader(path)?,
            None => policy::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?,
        };
        Ok(Lease {
            db: Some(db),
            history: self.clone(),
        })
    }
}

pub(crate) struct Lease {
    db: Option<Connection>,
    history: Arc<History>,
}
impl Deref for Lease {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.db.as_ref().expect("active lease")
    }
}
impl DerefMut for Lease {
    fn deref_mut(&mut self) -> &mut Connection {
        self.db.as_mut().expect("active lease")
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if !std::thread::panicking()
            && let Some(db) = self.db.take()
            && db.is_autocommit()
            && !db.is_busy()
        {
            let mut idle = self
                .history
                .idle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if idle.len() < 16 {
                idle.push(db);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn f12_clean_large_history_reads_header_without_copy_or_scan() {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DATABASE_FILE_NAME);
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE large_history(x BLOB);
            INSERT INTO large_history VALUES(zeroblob(33554432)); PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .unwrap();
        drop(db);
        assert!(path.metadata().unwrap().len() > 32 * 1024 * 1024);
        let statements = Arc::new(AtomicUsize::new(0));
        let count = statements.clone();
        let mut reader = immutable(&path).unwrap();
        reader
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(move |_: TraceEvent<'_>| {
                    count.fetch_add(1, Ordering::Relaxed);
                }),
            )
            .unwrap();
        let start = std::time::Instant::now();
        let mut history = History::default();
        assert!(!history.inspect_header(&path, &reader, FORMAT).unwrap());
        eprintln!("32 MiB clean history admission {:?}", start.elapsed());
        assert_eq!(statements.load(Ordering::Relaxed), 1);
        assert!(history.snapshot.get().is_none());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn f12_wal_uses_only_the_last_committed_page_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DATABASE_FILE_NAME);
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE t(x);
            PRAGMA wal_checkpoint(TRUNCATE); PRAGMA user_version=11; PRAGMA user_version=22;",
        )
        .unwrap();
        let wal = sidecar(&path, "-wal");
        assert_eq!(wal::committed_version(&wal).unwrap(), Some(22));
        let mut bytes = fs::read(&wal).unwrap();
        let torn = dir.path().join("torn");
        fs::write(&torn, &bytes[..bytes.len() - 1]).unwrap();
        assert_eq!(wal::committed_version(&torn).unwrap(), Some(11));
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&torn, bytes).unwrap();
        assert_eq!(wal::committed_version(&torn).unwrap(), Some(11));
        let (history, _, _) = History::admit(dir.path()).unwrap();
        assert!(history.read_only);
        assert!(history.snapshot.get().is_none());
        assert_eq!(policy::version(&history.lease(&path).unwrap()).unwrap(), 22);
    }

    #[test]
    fn corruption_signals() {
        for code in [rusqlite::ffi::SQLITE_CORRUPT, rusqlite::ffi::SQLITE_NOTADB] {
            assert!(damaged(&rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(code),
                None
            )));
        }
        for message in ["file is not a database", "database disk image is malformed"] {
            assert!(damaged(&rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(1),
                Some(message.into())
            )));
        }
        for code in [
            rusqlite::ffi::SQLITE_BUSY,
            rusqlite::ffi::SQLITE_CANTOPEN,
            rusqlite::ffi::SQLITE_FULL,
        ] {
            assert!(!damaged(&rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(code),
                None
            )));
        }
    }
    #[test]
    fn leases_reuse_connections() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let first = PersistenceService::initialize(a.path()).unwrap();
        let other = PersistenceService::initialize(b.path()).unwrap();
        first
            .connection()
            .unwrap()
            .execute_batch("CREATE TEMP TABLE lease_marker(id);")
            .unwrap();
        assert!(
            first
                .clone()
                .connection()
                .unwrap()
                .prepare("SELECT * FROM lease_marker")
                .is_ok()
        );
        assert!(
            other
                .connection()
                .unwrap()
                .prepare("SELECT * FROM lease_marker")
                .is_err()
        );
    }
    #[test]
    fn every_lease_has_full_durability() {
        let root = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(root.path()).unwrap();
        for db in [service.connection().unwrap(), service.connection().unwrap()] {
            assert_eq!(
                db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                "wal"
            );
            for (pragma, expected) in [
                ("synchronous", 2),
                ("journal_size_limit", 67108864),
                ("busy_timeout", 5000),
                ("foreign_keys", 1),
            ] {
                assert_eq!(
                    db.pragma_query_value(None, pragma, |r| r.get::<_, i64>(0))
                        .unwrap(),
                    expected
                );
            }
        }
    }
}
