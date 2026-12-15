//! Shared connection policy for the host database. Only core changes the file format.
use rusqlite::{Connection, OpenFlags, Result};
use std::path::Path;

// V91 recreates `runtime_slots` with `token TEXT PRIMARY KEY` (dropping the single-slot
// `job_class TEXT PRIMARY KEY` shape), bumping the incompatible file format from 0 to 1 (I21).
pub const FORMAT: i64 = 1;

pub fn version(db: &Connection) -> Result<i64> {
    db.query_row("PRAGMA user_version", [], |row| row.get(0))
}

pub fn configure(db: &Connection) -> Result<()> {
    db.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;
                      PRAGMA journal_size_limit=67108864; PRAGMA synchronous=FULL;",
    )
}

pub fn open(path: impl AsRef<Path>) -> Result<Connection> {
    open_with_flags(path, OpenFlags::default())
}

pub fn open_with_flags(path: impl AsRef<Path>, flags: OpenFlags) -> Result<Connection> {
    open_with_flags_for_format(path, flags, FORMAT)
}

pub fn open_with_flags_for_format(
    path: impl AsRef<Path>,
    flags: OpenFlags,
    max_format: i64,
) -> Result<Connection> {
    let db = Connection::open_with_flags(&path, flags)?;
    if version(&db)? > max_format {
        drop(db);
        return Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY);
    }
    configure(&db)?;
    Ok(db)
}
