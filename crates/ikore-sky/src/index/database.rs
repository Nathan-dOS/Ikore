use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ikore_text_policy::secret_redactor::SANITIZATION_POLICY_VERSION;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};

use crate::observatory::{ObservatoryError, ObservatoryErrorCode, is_symlink_or_reparse_point};

use super::{
    EmbeddingModelPin, GenerationIdentity, IndexError, IndexErrorCode, IndexJournalMode,
    SkyIndexHandle,
};

const SCHEMA: &str = include_str!("schema.sql");
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn index_unavailable() -> IndexError {
    IndexError {
        code: IndexErrorCode::IndexUnavailable,
        message: "The local Sky index is unavailable.".to_owned(),
    }
}

impl From<rusqlite::Error> for IndexError {
    fn from(_error: rusqlite::Error) -> Self {
        index_unavailable()
    }
}

pub(super) fn observatory_error(error: ObservatoryError) -> IndexError {
    match error.code {
        ObservatoryErrorCode::UnsupportedObservatoryFormat => IndexError {
            code: IndexErrorCode::UnsupportedObservatoryFormat,
            message: error.message,
        },
        ObservatoryErrorCode::StarSecret => IndexError {
            code: IndexErrorCode::StarSecret,
            message: error.message,
        },
        ObservatoryErrorCode::SanitizationFailed => IndexError {
            code: IndexErrorCode::SanitizationFailed,
            message: error.message,
        },
        _ => index_unavailable(),
    }
}

/// Returns the database and sidecar paths after validating the project ID and each path.
pub fn sky_index_artifact_paths(
    data_dir: &Path,
    project_id: &str,
) -> Result<[PathBuf; 3], IndexError> {
    validate_project_id(project_id)?;
    let directory = data_dir.join("sky");
    reject_invalid_path(&directory, true)?;
    let paths =
        ["", "-wal", "-shm"].map(|suffix| directory.join(format!("{project_id}.sqlite{suffix}")));
    for path in &paths {
        reject_invalid_path(path, false)?;
    }
    Ok(paths)
}

fn validate_project_id(project_id: &str) -> Result<(), IndexError> {
    if project_id.is_empty()
        || project_id.contains("..")
        || project_id.ends_with(['.', ' '])
        || project_id.chars().any(|ch| {
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
        || crate::coordinates::is_windows_device(project_id)
    {
        return Err(index_unavailable());
    }
    Ok(())
}

fn reject_invalid_path(path: &Path, expect_directory: bool) -> Result<(), IndexError> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if !is_symlink_or_reparse_point(&meta)
                && if expect_directory {
                    meta.is_dir()
                } else {
                    meta.is_file()
                } =>
        {
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(index_unavailable()),
    }
}

#[test]
fn rebuilds_corrupt_index() {
    let root = tempfile::tempdir().unwrap();
    let path = open_sky_index(root.path(), "test").unwrap().sqlite_path;
    fs::write(&path, b"invalid cache").unwrap();
    let rebuilt = open_sky_index(root.path(), "test").unwrap();
    assert!(rebuilt.active_generation.is_none());
    let db = Connection::open(rebuilt.sqlite_path).unwrap();
    for name in ["stars", "star_embeddings", "constellation_embeddings"] {
        assert_eq!(
            db.query_row(&format!("SELECT COUNT(*) FROM {name}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

pub fn open_sky_index(data_dir: &Path, project_id: &str) -> Result<SkyIndexHandle, IndexError> {
    let [sqlite_path, ..] = sky_index_artifact_paths(data_dir, project_id)?;
    let directory = sqlite_path.parent().ok_or_else(index_unavailable)?;
    fs::create_dir_all(directory).map_err(|_| index_unavailable())?;
    let paths = sky_index_artifact_paths(data_dir, project_id)?;
    if sqlite_path.exists() {
        let probe = Connection::open_with_flags(
            &sqlite_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        // Both embedding tables are derived, stored in the same per-project index.
        // Only quarantine positively damaged caches. A lock or access error propagates.
        let damaged = match probe.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))
        {
            Ok(status) => status != "ok",
            Err(e)
                if matches!(
                    e.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
                ) =>
            {
                true
            }
            Err(e) => return Err(e.into()),
        };
        drop(probe);
        if damaged {
            let dest = directory.join(format!(
                "corrupt-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_| index_unavailable())?
                    .as_nanos()
            ));
            fs::create_dir(&dest).map_err(|_| index_unavailable())?;
            for path in paths.iter().rev() {
                if path.try_exists().map_err(|_| index_unavailable())? {
                    fs::rename(
                        path,
                        dest.join(path.file_name().ok_or_else(index_unavailable)?),
                    )
                    .map_err(|_| index_unavailable())?;
                }
            }
        }
    }
    let connection = Connection::open_with_flags(
        &sqlite_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    require_wal(&connection, "PRAGMA journal_mode = WAL")?;
    connection.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")?;
    connection.execute_batch(SCHEMA)?;
    ensure_star_base_column(&connection)?;
    let active_generation = connection
        .query_row(
            "SELECT project_id, branch_ref, head_oid, format_version, generation_seq
             FROM sky_generations WHERE project_id = ?1 AND state = 'active'
             ORDER BY generation_seq DESC LIMIT 1",
            [project_id],
            read_generation,
        )
        .optional()?;
    Ok(SkyIndexHandle {
        sqlite_path,
        journal_mode: IndexJournalMode::Wal,
        active_generation,
    })
}

/// Adds the Star `base` column to an index created before it existed (`4-Q47`).
///
/// Rows written earlier keep a null `base`. The search reads that as an index that needs a
/// rebuild, never as an empty token.
fn ensure_star_base_column(connection: &Connection) -> Result<(), IndexError> {
    let present: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('stars') WHERE name = 'base')",
        [],
        |row| row.get(0),
    )?;
    if !present {
        connection.execute_batch("ALTER TABLE stars ADD COLUMN base TEXT")?;
    }
    Ok(())
}

fn require_wal(connection: &Connection, sql: &str) -> Result<(), IndexError> {
    let mode: String = connection.query_row(sql, [], |row| row.get(0))?;
    if mode.eq_ignore_ascii_case("wal") {
        Ok(())
    } else {
        Err(index_unavailable())
    }
}

pub(super) fn project_id(handle: &SkyIndexHandle) -> Result<&str, IndexError> {
    handle
        .sqlite_path
        .file_name()
        .and_then(|path| path.to_str())
        .and_then(|name| name.strip_suffix(".sqlite"))
        .ok_or_else(index_unavailable)
}

pub(super) fn connect(handle: &SkyIndexHandle, write: bool) -> Result<Connection, IndexError> {
    let project = project_id(handle)?;
    let data_dir = handle
        .sqlite_path
        .parent()
        .and_then(Path::parent)
        .ok_or_else(index_unavailable)?;
    let [path, ..] = sky_index_artifact_paths(data_dir, project)?;
    if path != handle.sqlite_path {
        return Err(index_unavailable());
    }
    let access = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let connection = Connection::open_with_flags(path, access | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    require_wal(&connection, "PRAGMA journal_mode")?;
    connection.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")?;
    Ok(connection)
}

pub(super) fn read_generation(row: &Row<'_>) -> rusqlite::Result<GenerationIdentity> {
    Ok(GenerationIdentity {
        project_id: row.get(0)?,
        branch_ref: row.get(1)?,
        head_oid: row.get(2)?,
        format_version: row.get(3)?,
        seq: row.get(4)?,
    })
}

pub(super) fn require_generation(
    connection: &Connection,
    project: &str,
    generation: &GenerationIdentity,
) -> Result<(), IndexError> {
    if generation.project_id != project {
        return Err(index_unavailable());
    }
    let stored = connection
        .query_row(
            "SELECT project_id, branch_ref, head_oid, format_version, generation_seq
             FROM sky_generations WHERE generation_seq = ?1",
            [generation.seq],
            read_generation,
        )
        .optional()?;
    if stored.as_ref() != Some(generation) {
        return Err(index_unavailable());
    }
    Ok(())
}

pub(super) struct GenerationSource<'a> {
    pub(super) project_id: &'a str,
    pub(super) branch_ref: &'a str,
    pub(super) head_oid: &'a str,
    pub(super) format_version: u32,
    pub(super) source_root: Option<&'a str>,
    pub(super) pin: &'a EmbeddingModelPin,
}

pub(super) fn publish_generation_record(
    connection: &Connection,
    source: &GenerationSource<'_>,
) -> Result<GenerationIdentity, IndexError> {
    connection.execute(
        "UPDATE sky_generations SET state = 'stale'
         WHERE project_id = ?1 AND branch_ref = ?2 AND state = 'active'",
        params![source.project_id, source.branch_ref],
    )?;
    Ok(connection.query_row(
        "INSERT INTO sky_generations(project_id, branch_ref, head_oid, format_version,
                                     model, model_digest, sanitization_policy_version, source_root, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'active')
         RETURNING project_id, branch_ref, head_oid, format_version, generation_seq",
        params![
            source.project_id,
            source.branch_ref,
            source.head_oid,
            source.format_version,
            source.pin.tag,
            source.pin.manifest_sha256,
            SANITIZATION_POLICY_VERSION,
            source.source_root,
        ],
        read_generation,
    )?)
}
