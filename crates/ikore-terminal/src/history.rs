//! Shared connection policy for the host database. Only core changes the file format.
use rusqlite::{Connection, OpenFlags, Result};
use std::path::Path;

// The first incompatible format change must bump this (not an additive migration).
pub const FORMAT: i64 = 0;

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
    let db = Connection::open_with_flags(&path, flags)?;
    if version(&db)? > FORMAT {
        drop(db);
        return Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY);
    }
    configure(&db)?;
    Ok(db)
}
