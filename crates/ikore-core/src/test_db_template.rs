//! Test-only database template (docs/testing.md, "Database template").
//!
//! Running all migrations on a new SQLite file costs about 4.5 s on Windows
//! (about 3 s of it in fsyncs), and hundreds of tests start from an empty data
//! directory. Opening an already migrated file costs about 30 ms. So the first
//! test process to need a database migrates a template file once, and every
//! later brand-new test database is a byte copy of it; `initialize` then runs
//! its normal path over an up-to-date schema (no migration is pending).
//!
//! Compiled only for `cfg(test)` or the `test-db-template` feature, which
//! only dev-dependencies enable (checked by scripts/check-crate-boundaries.ps1).
//! The template is keyed by every embedded migration's version, name and
//! checksum plus the SQLite version, so a new or edited migration builds a new
//! template. Any failure falls back to the ordinary migration path.
//! `IKORE_TEST_DB_TEMPLATE=off` disables the copy for a diagnosis run.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::embedded;

const DISABLE_VARIABLE: &str = "IKORE_TEST_DB_TEMPLATE";
const TEMPLATE_DIRECTORY: &str = "ikore-test-db-template";

/// Copies the migrated template to `db_path` when no database exists there.
/// Never replaces an existing file and never fails the caller.
pub(super) fn seed_if_absent(db_path: &Path) {
    if std::env::var(DISABLE_VARIABLE).is_ok_and(|value| value.eq_ignore_ascii_case("off")) {
        return;
    }
    if db_path.exists() {
        return;
    }
    let Some(template) = template_path() else {
        return;
    };
    if ensure_template(&template).is_err() {
        return;
    }
    let partial = db_path.with_extension("template-copy");
    let copied = fs::copy(&template, &partial).and_then(|_| {
        if db_path.exists() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        fs::rename(&partial, db_path)
    });
    if copied.is_err() {
        let _ = fs::remove_file(&partial);
    }
}

fn template_key() -> String {
    let mut hasher = DefaultHasher::new();
    rusqlite::version().hash(&mut hasher);
    for migration in embedded::migrations::runner().get_migrations() {
        migration.version().hash(&mut hasher);
        migration.name().hash(&mut hasher);
        migration.checksum().hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

/// `<target>/<profile>/ikore-test-db-template/<key>.sqlite`, next to the test
/// binaries (`cargo clean` removes it), or the system temp directory.
fn template_path() -> Option<PathBuf> {
    let file_name = format!("{}.sqlite", template_key());
    let profile_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent()?.parent().map(Path::to_path_buf));
    let base = profile_dir.unwrap_or_else(std::env::temp_dir);
    Some(base.join(TEMPLATE_DIRECTORY).join(file_name))
}

fn ensure_template(template: &Path) -> io::Result<()> {
    if template.exists() {
        return Ok(());
    }
    let directory = template
        .parent()
        .ok_or_else(|| io::Error::other("template path has no parent"))?;
    fs::create_dir_all(directory)?;
    // Unique build file per process: concurrent first runs never share one.
    let building = directory.join(format!(
        "{}.{}.building",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let built = migrate_into(&building);
    let published = built.and_then(|()| match fs::rename(&building, template) {
        Ok(()) => Ok(()),
        // Another process published the same template first.
        Err(_) if template.exists() => Ok(()),
        Err(error) => Err(error),
    });
    let _ = fs::remove_file(&building);
    published
}

/// The same migration step `initialize_with_dependencies` performs on a new
/// file: foreign keys off while the migrations run.
fn migrate_into(path: &Path) -> io::Result<()> {
    let mut connection = Connection::open(path).map_err(io::Error::other)?;
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .map_err(io::Error::other)?;
    embedded::migrations::runner()
        .run(&mut connection)
        .map_err(io::Error::other)?;
    connection
        .close()
        .map_err(|(_, error)| io::Error::other(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(path: &Path) -> Vec<(String, String, Option<String>)> {
        let connection = Connection::open(path).unwrap();
        let mut statement = connection
            .prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn history(path: &Path) -> Vec<(i64, String, String)> {
        let connection = Connection::open(path).unwrap();
        let mut statement = connection
            .prepare("SELECT version, name, checksum FROM refinery_schema_history ORDER BY version")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn a_seeded_database_has_the_schema_and_history_of_a_freshly_migrated_one() {
        let root = tempfile::tempdir().unwrap();
        let fresh = root.path().join("fresh.db");
        migrate_into(&fresh).unwrap();
        let seeded = root.path().join("seeded.db");
        seed_if_absent(&seeded);

        assert!(seeded.exists(), "the template should have been copied");
        assert_eq!(schema(&seeded), schema(&fresh));
        let seeded_history = history(&seeded);
        assert_eq!(seeded_history, history(&fresh));
        assert_eq!(
            seeded_history.len(),
            embedded::migrations::runner().get_migrations().len()
        );
    }

    #[test]
    fn an_existing_database_is_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let existing = root.path().join("existing.db");
        fs::write(&existing, b"not a template").unwrap();
        seed_if_absent(&existing);
        assert_eq!(fs::read(&existing).unwrap(), b"not a template");
        assert!(!existing.with_extension("template-copy").exists());
    }

    #[test]
    fn a_service_initialized_on_a_seeded_directory_has_no_pending_migration() {
        let root = tempfile::tempdir().unwrap();
        let service = super::super::PersistenceService::initialize(root.path()).unwrap();
        let history = history(service.database_path());
        let expected = embedded::migrations::runner().get_migrations().len();
        assert_eq!(history.len(), expected);
    }
}
