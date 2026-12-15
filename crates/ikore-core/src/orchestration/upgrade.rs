//! Upgrade helpers run under `AppCore`'s existing exclusive data-directory lock.
use super::{ContentSha256, publication};
use crate::persistence_service::PersistenceServiceError as Error;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

pub(crate) fn backup_before_upgrade(
    db: &Connection,
    directory: &Path,
    runner: &refinery::Runner,
) -> Result<(), Error> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='refinery_schema_history')",
        [],
        |r| r.get(0),
    )?;
    let version: i64 = if exists {
        db.query_row(
            "SELECT COALESCE(MAX(version),0) FROM refinery_schema_history",
            [],
            |r| r.get(0),
        )?
    } else {
        0
    };
    let mode: String = db.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    let target = runner
        .get_migrations()
        .iter()
        .map(|m| i64::from(m.version()))
        .max()
        .unwrap_or_default();
    if version >= target && mode == "wal" {
        return Ok(());
    }

    // Publish a verified snapshot without replacing a previous recovery point.
    // Identical retries reuse it. An unrelated or older snapshot cannot satisfy
    // the backup requirement for a different history in the same directory.
    let file = tempfile::NamedTempFile::new_in(directory)?;
    db.execute("VACUUM INTO ?1", params![file.path().to_string_lossy()])?;
    {
        let check =
            Connection::open_with_flags(file.path(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let integrity: String = check.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Err(Error::Validation(
                "The recovery snapshot is invalid.".into(),
            ));
        }
    }
    file.as_file().sync_all()?;
    let hash = crate::file_digest(file.path())?;
    let id = uuid::Uuid::parse_str(&hash[..32]).expect("32 hexadecimal digits");
    let backup = directory.join(format!(
        "{}.pre-v{target}.{id}.db",
        crate::app_names::snapshot_prefix()
    ));
    if backup.try_exists()? {
        if backup.symlink_metadata()?.is_file() && crate::file_digest(&backup)? == hash {
            return Ok(());
        }
        return Err(Error::Validation(
            "The recovery snapshot path is occupied.".into(),
        ));
    }
    file.persist_noclobber(backup)
        .map_err(|e| Error::Io(e.error))?;
    Ok(())
}

/// Reconciles historical checksum drift caused by Git EOL conversion (CRLF on Windows
/// checkouts vs. LF elsewhere) without weakening refinery's tamper detection: a stored
/// checksum is only ever patched when it matches the checksum of the *same* migration
/// name/version/sql with the opposite line-ending convention. Any other mismatch
/// (a genuinely edited or corrupted migration) is left untouched, so `runner.run()`
/// still surfaces refinery's own mismatch error for it.
pub(crate) fn reconcile_migration_checksums(
    db: &Connection,
    runner: &refinery::Runner,
) -> Result<(), Error> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='refinery_schema_history')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(());
    }

    for migration in runner.get_migrations() {
        let version = migration.version() as i64;
        let checksum = migration.checksum().to_string();
        let stored: Option<String> = db
            .query_row(
                "SELECT checksum FROM refinery_schema_history WHERE version=?1",
                params![version],
                |r| r.get(0),
            )
            .optional()?;
        let Some(stored) = stored else {
            continue;
        };
        if stored == checksum {
            continue;
        }

        let Some(sql) = migration.sql() else {
            continue;
        };
        let alt_sql = if sql.contains("\r\n") {
            sql.replace("\r\n", "\n")
        } else {
            sql.replace('\n', "\r\n")
        };
        let alt_checksum = refinery::Migration::unapplied(&migration.to_string(), &alt_sql)
            .map_err(Error::Migration)?
            .checksum()
            .to_string();
        if stored == alt_checksum {
            db.execute(
                "UPDATE refinery_schema_history SET checksum=?1 WHERE version=?2",
                params![checksum, version],
            )?;
        }
    }

    Ok(())
}

pub(crate) fn adapt_legacy(db: &mut Connection) -> Result<(), Error> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // Conflicting aliases remain visible in Settings; route resolution fails closed.
    tx.execute("DELETE FROM provider_route_bindings AS a WHERE a.stage='Specification' AND EXISTS(SELECT 1 FROM provider_route_bindings c WHERE c.project_id=a.project_id AND c.agent_role=a.agent_role AND c.stage='SPECIFICATION' AND c.route_id=a.route_id AND c.enabled=a.enabled)", [])?;
    tx.execute("UPDATE provider_route_bindings AS a SET stage='SPECIFICATION' WHERE a.stage='Specification' AND NOT EXISTS(SELECT 1 FROM provider_route_bindings c WHERE c.project_id=a.project_id AND c.agent_role=a.agent_role AND c.stage='SPECIFICATION')", [])?;
    let artifacts = tx.prepare("SELECT a.id,a.pulsation_id,a.name,a.kind,a.relative_path,a.content_sha256,p.workspace_path FROM artifacts a JOIN pulsations u ON u.id=a.pulsation_id JOIN projects p ON p.id=u.project_id WHERE a.producer_job_id IS NULL AND a.legacy_adaptation IS NULL")?
        .query_map([], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,Option<String>>(5)?,r.get::<_,String>(6)?)))?.collect::<Result<Vec<_>,_>>()?;
    for (id, pulse, name, kind, path, old_hash, root) in artifacts {
        let outputs = tx.prepare("SELECT o.structured_output,j.id,j.kind FROM agent_run_outputs o JOIN jobs j ON j.id=o.job_id JOIN agent_runs r ON r.id=o.agent_run_id WHERE o.pulsation_id=?1 AND j.status='done' AND r.status='done' AND o.validation_error IS NULL")?
            .query_map([&pulse], |r| Ok((r.get::<_,Option<String>>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?.collect::<Result<Vec<_>,_>>()?;
        let mut matches = Vec::new();
        for (json, job, job_kind) in outputs {
            let Some(value) = json.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            else {
                continue;
            };
            if !matches!(
                value["statusUpdate"].as_str(),
                Some("advance" | "checkpoint_ready")
            ) {
                continue;
            }
            for (position, entry) in value["artifacts"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                // The V1 runtime trimmed artifact bytes before hashing/writing. Preserve that behavior ONLY here.
                let content = entry["content"].as_str().unwrap_or("").trim();
                let hash = ContentSha256::of(content.as_bytes());
                if !content.is_empty()
                    && entry["name"].as_str().map(str::trim) == Some(name.as_str())
                    && entry["kind"].as_str().map(str::trim) == Some(kind.as_str())
                    && entry["relativePath"].as_str().map(str::trim) == path.as_deref()
                    && old_hash.as_deref().is_none_or(|h| h == hash.as_str())
                    && let Some(stage) = job_kind
                        .strip_prefix("run_stage::")
                        .and_then(super::catalog::parse_stage)
                {
                    matches.push((job.clone(), stage, position, content.to_owned(), hash));
                }
            }
        }
        if matches.len() != 1 {
            tx.execute(
                "UPDATE artifacts SET legacy_adaptation='unavailable_or_ambiguous' WHERE id=?1",
                [&id],
            )?;
            continue;
        }
        let (job, stage, position, content, hash) = matches.remove(0);
        let stage_name = stage.as_db_value();
        let approved: bool = !stage.requires_checkpoint() || tx.query_row("SELECT EXISTS(SELECT 1 FROM checkpoints WHERE pulsation_id=?1 AND stage IN (?2,?3) AND status='approved')",params![pulse,stage_name,if stage_name=="SPECIFICATION" {"Specification"} else {stage_name}],|r|r.get(0))?;
        let publication = match path.as_deref() {
            None => "not_required",
            Some(path)
                if publication::observed_hash(Path::new(&root), path)
                    .ok()
                    .flatten()
                    .as_ref()
                    == Some(&hash) =>
            {
                "applied"
            }
            Some(_) => "conflict",
        };
        tx.execute("UPDATE artifacts SET content=?1,content_sha256=?2,producer_job_id=?3,producer_stage=?4,generation=1,input_revision=1,producer_state_version=1,output_position=?5,acceptance=?6,publication_state=?7,legacy_adaptation='v1_trimmed_exact' WHERE id=?8",
            params![content,hash.as_str(),job,stage_name,position,if approved {"accepted"} else {"candidate"},publication,id])?;
    }
    // Repair the old crash window: status checkpoint committed before its row.
    tx.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,state_version) SELECT 'recovered:'||p.id,p.id,p.stage,'waiting',p.updated_at,p.updated_at,p.state_version FROM pulsations p WHERE p.status='checkpoint' AND NOT EXISTS(SELECT 1 FROM checkpoints c WHERE c.pulsation_id=p.id AND c.status='waiting')", [])?;
    // V9 artifacts are adapted after migrations, so seed missing baselines here as well.
    tx.execute("INSERT OR IGNORE INTO project_file_baselines(project_id,relative_path,content_sha256,updated_at) SELECT project_id,relative_path,content_sha256,updated_at FROM (SELECT p.project_id,a.relative_path,a.content_sha256,a.updated_at,ROW_NUMBER() OVER (PARTITION BY p.project_id,lower(a.relative_path) ORDER BY COALESCE(o.updated_at,a.updated_at) DESC,a.id DESC) AS position FROM artifacts a JOIN pulsations p ON p.id=a.pulsation_id LEFT JOIN artifact_publications o ON o.artifact_id=a.id WHERE a.publication_state='applied' AND a.relative_path IS NOT NULL) WHERE position=1",[])?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_before_upgrade_succeeds_on_a_valid_pre_v24_database() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("source.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE refinery_schema_history (version INTEGER PRIMARY KEY, checksum TEXT)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO refinery_schema_history (version, checksum) VALUES (23, 'test')",
            [],
        )
        .unwrap();
        conn.execute(
            "CREATE VIRTUAL TABLE companion_agent_output_fts USING fts5(content)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO companion_agent_output_fts (content) VALUES ('test message')",
            [],
        )
        .unwrap();

        let runner =
            refinery::Runner::new(&[
                refinery::Migration::unapplied("V24__fixture", "SELECT 1;").unwrap()
            ]);
        let result = backup_before_upgrade(&conn, temp.path(), &runner);
        assert!(result.is_ok(), "Backup failed: {:?}", result);
    }
}
