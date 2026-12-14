//! Persistent Sky Git state (`V83__sky_git_state.sql`, `4-Q80`, `4-Q81`) and project-open
//! recovery ordering (`4-Q83`, `BS-R12`, `BS-R13`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use ikore_sky::events::{SkyEventCause, SkyEventCauseKind};
use ikore_sky::git_branch::{
    BranchSwitchError, BranchSwitchErrorCode, GitRunner, InterruptionRecoveryPlan,
    PublicationReceipt, check_observatory_manifest_format_version, format_publication_trailer,
    hash_object_with_filters, is_object_readable, is_valid_publication_id, issue_publication_id,
    plan_interruption_recovery, read_current_branch_name, read_head_oid, read_unmerged_paths,
};
use ikore_sky::human_edits::{HumanEditStateSnapshot, HumanEditStore};
use ikore_sky::index::{
    oldest_retained_generation_created_at, open_sky_index, prune_retired_generations,
    rebuild_index_isolating_invalid_stars, sky_index_artifact_paths,
};
use ikore_sky::observatory::recover_observatory_root_with_preservation_root;
use rusqlite::{Connection, OptionalExtension, params};

use crate::persistence_service::PersistenceServiceError;

use super::app::SkyApp;

/// Fixed `head_oid` marker stored in `sky_human_edit_state` for non-Git Nebula Observatories (`4-Q80`, `N26`).
pub const NEBULA_HEAD_OID_MARKER: &str = "-";

/// Retention window in days for bound publication receipts before cleanup on project open (`4-Q80`).
pub const BOUND_RECEIPT_RETENTION_DAYS: i64 = 30;

/// Per-project `sky_ui_flags` key recording that the first-time Star orientation card was shown (`4-Q111`, `HE-R05`).
pub const SKY_FLAG_HUMAN_EDIT_ORIENTATION_CARD: &str = "human_edit_orientation_card";

/// User-scoped (`project_id IS NULL`) `sky_ui_flags` key recording that the first-edit English notice was shown (`4-Q111`, `HE-R12`).
pub const SKY_FLAG_OBSERVATORY_ENGLISH_NOTICE_SEEN: &str = "observatory_english_notice_seen";

/// Each ordered phase executed when opening a project's Sky (`4-Q83`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectOpenRecoveryStep {
    RecoverObservatoryJournals,
    CheckManifestFormatVersion,
    RecoverInterruptedIndex,
    RecoverSkyEvents,
    RestoreHumanEditStateAndCleanup,
}

/// Summary of the ordered project-open recovery and cleanup sequence (`4-Q80`, `4-Q83`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectOpenRecoveryReport {
    pub steps_executed: Vec<ProjectOpenRecoveryStep>,
    pub manifest_version: Option<u32>,
    pub branch_ref: String,
    pub head_oid: String,
    pub interruption_plan: InterruptionRecoveryPlan,
    pub expired_receipts_removed: usize,
    pub stale_human_states_removed: usize,
}

/// Inserts a new unbound local publication receipt into `sky_publication_receipts` (`4-Q80`, `BS-R14`).
pub fn save_publication_receipt(
    db: &Connection,
    receipt: &PublicationReceipt,
) -> Result<(), PersistenceServiceError> {
    let path_blobs_json = serde_json::to_string(&receipt.path_blobs)
        .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
    db.execute(
        "INSERT INTO sky_publication_receipts(
            publication_id, project_id, branch_ref, base_oid, path_blobs_json
         ) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            receipt.publication_id,
            receipt.project_id,
            receipt.branch_ref,
            receipt.base_oid,
            path_blobs_json
        ],
    )?;
    Ok(())
}

/// Loads all unbound publication receipts for `(project_id, branch_ref)` in deterministic ID order (`4-Q81`).
pub fn load_unbound_publication_receipts(
    db: &Connection,
    project_id: &str,
    branch_ref: &str,
) -> Result<Vec<PublicationReceipt>, PersistenceServiceError> {
    let mut stmt = db.prepare(
        "SELECT publication_id, project_id, branch_ref, base_oid, path_blobs_json
         FROM sky_publication_receipts
         WHERE project_id = ?1 AND branch_ref = ?2 AND bound_commit_oid IS NULL
         ORDER BY publication_id ASC",
    )?;
    let rows = stmt.query_map(params![project_id, branch_ref], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
        ))
    })?;
    let mut receipts = Vec::new();
    for row in rows {
        let (publication_id, proj, branch, base_oid, json) = row?;
        let path_blobs: Vec<(String, Option<String>)> = serde_json::from_str(&json)
            .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
        receipts.push(PublicationReceipt {
            publication_id,
            project_id: proj,
            branch_ref: branch,
            base_oid,
            path_blobs,
        });
    }
    Ok(receipts)
}

/// Loads one publication receipt together with its optional bound commit OID (`4-Q80`, `4-Q81`).
pub fn load_publication_receipt(
    db: &Connection,
    publication_id: &str,
) -> Result<Option<(PublicationReceipt, Option<String>)>, PersistenceServiceError> {
    let row: Option<(String, String, String, String, String, Option<String>)> = db
        .query_row(
            "SELECT publication_id, project_id, branch_ref, base_oid, path_blobs_json, bound_commit_oid
             FROM sky_publication_receipts
             WHERE publication_id = ?1",
            [publication_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((id, project_id, branch_ref, base_oid, json, bound)) = row else {
        return Ok(None);
    };
    let path_blobs: Vec<(String, Option<String>)> = serde_json::from_str(&json)
        .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
    Ok(Some((
        PublicationReceipt {
            publication_id: id,
            project_id,
            branch_ref,
            base_oid,
            path_blobs,
        },
        bound,
    )))
}

/// Binds qualifying publication receipts to `commit_oid` strictly AFTER `git update-ref` succeeds (`4-Q81`).
pub fn bind_publication_receipts_to_commit(
    db: &Connection,
    publication_ids: &[String],
    commit_oid: &str,
) -> Result<usize, PersistenceServiceError> {
    if publication_ids.is_empty() {
        return Ok(0);
    }
    let bound_at = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let mut updated = 0usize;
    for pub_id in publication_ids {
        updated += db.execute(
            "UPDATE sky_publication_receipts
                SET bound_commit_oid = ?2, bound_at = ?3
              WHERE publication_id = ?1 AND bound_commit_oid IS NULL",
            params![pub_id, commit_oid, bound_at],
        )?;
    }
    Ok(updated)
}

/// Deletes publication receipts for `project_id` bound more than 30 days before `now` (`4-Q80`).
pub fn cleanup_expired_publication_receipts(
    db: &Connection,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<usize, PersistenceServiceError> {
    let cutoff = (now - ChronoDuration::days(BOUND_RECEIPT_RETENTION_DAYS))
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
    let deleted = db.execute(
        "DELETE FROM sky_publication_receipts
         WHERE project_id = ?1
           AND bound_commit_oid IS NOT NULL
           AND bound_at IS NOT NULL
           AND bound_at < ?2",
        params![project_id, cutoff],
    )?;
    Ok(deleted)
}

/// Core function backing `"Copy publication trailer"` (`BS-R14`, `4-Q81`; button is `4h`).
///
/// Returns the exact single line `Ikore-Publication: <publicationId>` without touching HEAD or staging.
pub fn copy_publication_trailer_line(publication_id: &str) -> Result<String, BranchSwitchError> {
    let trimmed = publication_id.trim();
    if !is_valid_publication_id(trimmed) {
        return Err(BranchSwitchError {
            code: BranchSwitchErrorCode::SwitchFailed,
            message: "Invalid publication identifier.".to_owned(),
        });
    }
    Ok(format_publication_trailer(trimmed))
}

/// Persists `HumanEditStore` for `(project_id, checkout_key, head_oid)` (`4-Q80`).
///
/// For code projects `checkout_key` is the branch name; for Nebula `head_oid` is [`NEBULA_HEAD_OID_MARKER`].
pub fn save_human_edit_state(
    db: &Connection,
    project_id: &str,
    checkout_key: &str,
    head_oid: &str,
    store: &HumanEditStore,
) -> Result<(), PersistenceServiceError> {
    let state_json = serde_json::to_string(&store.snapshot())
        .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
    let now = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    db.execute(
        "INSERT INTO sky_human_edit_state(project_id, checkout_key, head_oid, state_json, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(project_id, checkout_key, head_oid) DO UPDATE SET
             state_json = excluded.state_json,
             updated_at = excluded.updated_at",
        params![project_id, checkout_key, head_oid, state_json, now],
    )?;
    Ok(())
}

/// Loads `HumanEditStore` strictly isolated to `(project_id, checkout_key, head_oid)` (`4-Q80`).
pub fn load_human_edit_state(
    db: &Connection,
    project_id: &str,
    checkout_key: &str,
    head_oid: &str,
) -> Result<HumanEditStore, PersistenceServiceError> {
    Ok(
        load_human_edit_state_if_present(db, project_id, checkout_key, head_oid)?
            .unwrap_or_else(HumanEditStore::new),
    )
}

/// Loads `HumanEditStore` for `(project_id, checkout_key, head_oid)` when a row exists, returning
/// `None` if no state has been saved for that checkout yet (`5-Q12` (4)).
pub fn load_human_edit_state_if_present(
    db: &Connection,
    project_id: &str,
    checkout_key: &str,
    head_oid: &str,
) -> Result<Option<HumanEditStore>, PersistenceServiceError> {
    let json: Option<String> = db
        .query_row(
            "SELECT state_json
             FROM sky_human_edit_state
             WHERE project_id = ?1 AND checkout_key = ?2 AND head_oid = ?3",
            params![project_id, checkout_key, head_oid],
            |row| row.get(0),
        )
        .optional()?;
    let Some(raw) = json else {
        return Ok(None);
    };
    let snapshot: HumanEditStateSnapshot = serde_json::from_str(&raw)
        .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
    Ok(Some(HumanEditStore::from_snapshot(snapshot)))
}

/// Loads the most recently updated `HumanEditStore` for `(project_id, checkout_key)` from a
/// previous `HEAD` (excluding `exclude_head_oid` and the Nebula marker) so active human-edit
/// incidents on unchanged Constellations can migrate across `HEAD` changes (`5-Q12` (4)).
pub fn load_latest_human_edit_state_for_branch(
    db: &Connection,
    project_id: &str,
    checkout_key: &str,
    exclude_head_oid: &str,
) -> Result<Option<(String, HumanEditStore)>, PersistenceServiceError> {
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT head_oid, state_json
             FROM sky_human_edit_state
             WHERE project_id = ?1
               AND checkout_key = ?2
               AND head_oid != ?3
               AND head_oid != ?4
             ORDER BY updated_at DESC, rowid DESC
             LIMIT 1",
            params![
                project_id,
                checkout_key,
                exclude_head_oid,
                NEBULA_HEAD_OID_MARKER
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((prev_head_oid, raw)) = row else {
        return Ok(None);
    };
    let snapshot: HumanEditStateSnapshot = serde_json::from_str(&raw)
        .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
    Ok(Some((
        prev_head_oid,
        HumanEditStore::from_snapshot(snapshot),
    )))
}

/// Deletes stale human-edit states for non-current HEADs older than `oldest_retained_generation_created_at` (`4-Q80`).
pub fn cleanup_stale_human_edit_states(
    db: &Connection,
    project_id: &str,
    current_checkout_key: &str,
    current_head_oid: &str,
    oldest_retained_generation_created_at: Option<&str>,
) -> Result<usize, PersistenceServiceError> {
    let Some(cutoff) = oldest_retained_generation_created_at else {
        return Ok(0);
    };
    let deleted = db.execute(
        "DELETE FROM sky_human_edit_state
         WHERE project_id = ?1
           AND NOT (checkout_key = ?2 AND head_oid = ?3)
           AND head_oid != ?4
           AND updated_at < ?5",
        params![
            project_id,
            current_checkout_key,
            current_head_oid,
            NEBULA_HEAD_OID_MARKER,
            cutoff
        ],
    )?;
    Ok(deleted)
}

/// Returns whether `flag` has already been recorded in `sky_ui_flags` (`V84`, `4-Q111`).
///
/// Pass `Some(project_id)` for per-project flags and `None` for user-scoped flags.
pub fn has_sky_ui_flag(
    db: &Connection,
    project_id: Option<&str>,
    flag: &str,
) -> Result<bool, PersistenceServiceError> {
    let exists: bool = match project_id {
        Some(pid) => db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sky_ui_flags WHERE project_id = ?1 AND flag = ?2)",
            params![pid, flag],
            |row| row.get(0),
        )?,
        None => db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sky_ui_flags WHERE project_id IS NULL AND flag = ?1)",
            params![flag],
            |row| row.get(0),
        )?,
    };
    Ok(exists)
}

/// Atomically records `flag` in `sky_ui_flags` (`V84`, `4-Q111`), returning `true` ONLY on the
/// very first insertion for that scope (`Some(project_id)` or user-scoped `None`).
pub fn claim_sky_ui_flag_once(
    db: &Connection,
    project_id: Option<&str>,
    flag: &str,
) -> Result<bool, PersistenceServiceError> {
    let now = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let inserted = db.execute(
        "INSERT OR IGNORE INTO sky_ui_flags(project_id, flag, set_at)
         VALUES (?1, ?2, ?3)",
        params![project_id, flag, now],
    )?;
    Ok(inserted > 0)
}

/// Persists a `[Keep quarantined]` dismissal for `(project_id, branch_ref, generation_seq)` (`V84`, `4-Q111`).
pub fn dismiss_sky_git_import(
    db: &Connection,
    project_id: &str,
    branch_ref: &str,
    generation_seq: u64,
) -> Result<(), PersistenceServiceError> {
    let now = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let seq = i64::try_from(generation_seq).unwrap_or(i64::MAX);
    db.execute(
        "INSERT OR IGNORE INTO sky_dismissed_git_imports(
            project_id, branch_ref, generation_seq, dismissed_at
         ) VALUES (?1, ?2, ?3, ?4)",
        params![project_id, branch_ref, seq, now],
    )?;
    Ok(())
}

/// Loads all dismissed Git import `generation_seq` values for `(project_id, branch_ref)` (`V84`, `4-Q111`).
pub fn load_dismissed_sky_git_imports(
    db: &Connection,
    project_id: &str,
    branch_ref: &str,
) -> Result<HashSet<u64>, PersistenceServiceError> {
    let mut stmt = db.prepare(
        "SELECT generation_seq
         FROM sky_dismissed_git_imports
         WHERE project_id = ?1 AND branch_ref = ?2",
    )?;
    let rows = stmt.query_map(params![project_id, branch_ref], |row| row.get::<_, i64>(0))?;
    let mut seqs = HashSet::new();
    for row in rows {
        if let Ok(seq) = u64::try_from(row?) {
            seqs.insert(seq);
        }
    }
    Ok(seqs)
}

/// Persists an auto-revert persistent red banner in `sky_persistent_red_banners` (`V86`, `5-Q12` (3)).
///
/// Only persistent red banners are stored durably across restarts; all other human-edit notices
/// remain in memory only (`4-Q115`, `5-Q12`). Returns the durable `banner_id`.
#[allow(clippy::too_many_arguments)]
pub fn save_persistent_red_banner(
    db: &Connection,
    project_id: &str,
    notification: &ikore_sky::human_edits::HumanEditNotification,
    incident_revision_hash: &str,
    primary_star_id: Option<&ikore_sky::observatory::StarId>,
    primary_error_code: Option<ikore_sky::human_edits::HumanEditErrorCode>,
    recorded_at_ms: u64,
) -> Result<u64, PersistenceServiceError> {
    let notification_json = serde_json::to_string(notification)
        .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
    let recorded = i64::try_from(recorded_at_ms).unwrap_or(i64::MAX);
    db.execute(
        "INSERT INTO sky_persistent_red_banners(
             project_id, constellation_path, notification_json, incident_revision_hash,
             primary_star_id, primary_error_code, recorded_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            project_id,
            notification.constellation_path,
            notification_json,
            incident_revision_hash,
            primary_star_id.map(|s| s.0.as_str()),
            primary_error_code.map(ikore_sky::human_edits::HumanEditErrorCode::as_str),
            recorded,
        ],
    )?;
    Ok(u64::try_from(db.last_insert_rowid()).unwrap_or(1))
}

/// Persisted row returned from `sky_persistent_red_banners` (`V86`, `5-Q12` (3)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedRedBannerRow {
    pub banner_id: u64,
    pub project_id: String,
    pub notification: ikore_sky::human_edits::HumanEditNotification,
    pub incident_revision_hash: String,
    pub primary_star_id: Option<ikore_sky::observatory::StarId>,
    pub primary_error_code: Option<String>,
    pub recorded_at_ms: u64,
}

/// Loads all undismissed persistent red banners for `project_id` in insertion order (`V86`, `5-Q12` (3)).
pub fn load_persistent_red_banners(
    db: &Connection,
    project_id: &str,
) -> Result<Vec<PersistedRedBannerRow>, PersistenceServiceError> {
    let mut stmt = db.prepare(
        "SELECT banner_id, project_id, notification_json, incident_revision_hash,
                primary_star_id, primary_error_code, recorded_at_ms
           FROM sky_persistent_red_banners
          WHERE project_id = ?1
          ORDER BY banner_id ASC",
    )?;
    let rows = stmt.query_map([project_id], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, i64>(6)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, pid, json, rev_hash, star_id, error_code, recorded) = row?;
        let Ok(notification) =
            serde_json::from_str::<ikore_sky::human_edits::HumanEditNotification>(&json)
        else {
            continue;
        };
        out.push(PersistedRedBannerRow {
            banner_id: u64::try_from(id).unwrap_or(0),
            project_id: pid,
            notification,
            incident_revision_hash: rev_hash,
            primary_star_id: star_id.map(ikore_sky::observatory::StarId),
            primary_error_code: error_code,
            recorded_at_ms: u64::try_from(recorded).unwrap_or(0),
        });
    }
    Ok(out)
}

/// Deletes a persisted red banner after the user explicitly dismisses it (`V86`, `5-Q12` (3)).
pub fn delete_persistent_red_banner(
    db: &Connection,
    project_id: &str,
    banner_id: u64,
) -> Result<bool, PersistenceServiceError> {
    let id = i64::try_from(banner_id).unwrap_or(i64::MAX);
    let deleted = db.execute(
        "DELETE FROM sky_persistent_red_banners
          WHERE project_id = ?1 AND banner_id = ?2",
        params![project_id, id],
    )?;
    Ok(deleted > 0)
}

impl SkyApp {
    /// Local host-trusted preservation directory outside Git used by `4a` `Revert` recovery (`4-Q83`).
    pub fn preservation_dir(&self, project_id: &str) -> PathBuf {
        self.index_dir().join("preservation").join(project_id)
    }

    /// Returns `"Ikore-Publication: <id>"` for external Git clients without touching the repo (`4-Q81`).
    pub fn copy_publication_trailer(
        &self,
        publication_id: &str,
    ) -> Result<String, BranchSwitchError> {
        copy_publication_trailer_line(publication_id)
    }

    /// Saves `store` both in memory and durably in `sky_human_edit_state` for `(project_id, checkout_key, head_oid)` (`4-Q80`).
    pub fn save_project_human_edit_store(
        &self,
        project_id: &str,
        checkout_key: &str,
        head_oid: &str,
        store: HumanEditStore,
    ) -> Result<(), PersistenceServiceError> {
        let db = ikore_terminal::history::open(self.db_path())?;
        save_human_edit_state(&db, project_id, checkout_key, head_oid, &store)?;
        self.human_edits_map().insert(
            (
                project_id.to_owned(),
                checkout_key.to_owned(),
                head_oid.to_owned(),
            ),
            store,
        );
        self.bump_project_revision(project_id);
        Ok(())
    }

    /// Loads `HumanEditStore` for `(project_id, checkout_key, head_oid)` from `sky_human_edit_state`
    /// and caches it in memory (`4-Q80`).
    pub fn load_project_human_edit_store(
        &self,
        project_id: &str,
        checkout_key: &str,
        head_oid: &str,
    ) -> Result<HumanEditStore, PersistenceServiceError> {
        let db = ikore_terminal::history::open(self.db_path())?;
        let store = load_human_edit_state(&db, project_id, checkout_key, head_oid)?;
        self.human_edits_map().insert(
            (
                project_id.to_owned(),
                checkout_key.to_owned(),
                head_oid.to_owned(),
            ),
            store.clone(),
        );
        Ok(store)
    }

    /// Records a local [`PublicationReceipt`] in `sky_publication_receipts` computing each blob OID
    /// with `git hash-object --path=<p> --stdin` (or `None` on deletion) (`4-Q80`, `BS-R14`).
    pub fn record_publication_receipt_for_paths_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        published_repo_paths: &[String],
        git: &dyn GitRunner,
    ) -> Result<Option<PublicationReceipt>, BranchSwitchError> {
        if published_repo_paths.is_empty() {
            return Ok(None);
        }
        if !workspace_root
            .ancestors()
            .any(|dir| dir.join(".git").exists())
        {
            return Ok(None);
        }
        let db = ikore_terminal::history::open(self.db_path()).map_err(|_| BranchSwitchError {
            code: BranchSwitchErrorCode::IndexUnavailable,
            message: "The Sky index is not ready.".to_owned(),
        })?;
        let project_exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                [project_id],
                |row| row.get(0),
            )
            .unwrap_or(false);
        if !project_exists {
            return Ok(None);
        }

        let probe = git.run(workspace_root, &["rev-parse", "--git-dir"], None, true)?;
        if !probe.success {
            return Ok(None);
        }
        let branch_ref = read_current_branch_name(git, workspace_root)?;
        let base_oid = read_head_oid(git, workspace_root).unwrap_or_default();

        let mut path_blobs = Vec::with_capacity(published_repo_paths.len());
        for rel in published_repo_paths {
            let norm = rel.replace('\\', "/").trim_start_matches("./").to_owned();
            let disk = workspace_root.join(&norm);
            let blob = match fs::read(&disk) {
                Ok(bytes) => Some(hash_object_with_filters(
                    git,
                    workspace_root,
                    &norm,
                    &bytes,
                )?),
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Err(_) => {
                    return Err(BranchSwitchError {
                        code: BranchSwitchErrorCode::SwitchFailed,
                        message: format!("Failed to read published file {norm}."),
                    });
                }
            };
            path_blobs.push((norm, blob));
        }

        let receipt = PublicationReceipt {
            publication_id: issue_publication_id(),
            project_id: project_id.to_owned(),
            branch_ref,
            base_oid,
            path_blobs,
        };
        save_publication_receipt(&db, &receipt).map_err(|_| BranchSwitchError {
            code: BranchSwitchErrorCode::IndexUnavailable,
            message: "The Sky index is not ready.".to_owned(),
        })?;
        Ok(Some(receipt))
    }

    /// Executes the exact 5-step opening order of `4-Q83` plus `4-Q80` retention cleanup for a
    /// project opened in Ikore.
    pub fn open_project_sky(
        &self,
        project_id: &str,
        workspace_root: &Path,
    ) -> Result<ProjectOpenRecoveryReport, BranchSwitchError> {
        let observatory_root = workspace_root.join("observatory");
        let preservation_dir = self.preservation_dir(project_id);
        let has_git = workspace_root
            .ancestors()
            .any(|dir| dir.join(".git").exists());
        if has_git {
            let git = self.shared_git_runner()?;
            self.open_project_sky_with_runner(
                project_id,
                workspace_root,
                &observatory_root,
                &preservation_dir,
                Some(git),
            )
        } else {
            self.open_project_sky_with_runner(
                project_id,
                workspace_root,
                &observatory_root,
                &preservation_dir,
                None,
            )
        }
    }

    /// Parameterized project-open recovery taking an explicit `observatory_root` (serving both
    /// code projects and future Nebula Observatories, `4-Q83`).
    ///
    /// Exact order (`4-Q83`):
    /// 1. `recover_observatory_root_with_preservation_root` BEFORE any Observatory read;
    /// 2. `check_observatory_manifest_format_version` (`BS-R12`);
    /// 3. Interruption recovery / rebuild (`BS-R13`);
    /// 4. `4f` event recovery (`recover_project_events`);
    /// 5. Restore `HumanEditStore` for `(project_id, branch, HEAD)` and run `4-Q80` cleanup.
    pub fn open_project_sky_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        observatory_root: &Path,
        local_preservation_dir: &Path,
        git: Option<&dyn GitRunner>,
    ) -> Result<ProjectOpenRecoveryReport, BranchSwitchError> {
        let guard_arc = self.project_branch_lock(project_id);
        let _project_guard = guard_arc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut steps_executed = Vec::with_capacity(5);

        // Step 1 (`4-Q83`): recover pending journals with local Revert preservation root BEFORE any read.
        recover_observatory_root_with_preservation_root(observatory_root, local_preservation_dir)
            .map_err(|error| BranchSwitchError {
            code: BranchSwitchErrorCode::IndexUnavailable,
            message: error.message,
        })?;
        steps_executed.push(ProjectOpenRecoveryStep::RecoverObservatoryJournals);

        // Step 2 (`4-Q83`, `BS-R12`): validate manifest `format_version` before interpreting Stars.
        let manifest_version = check_observatory_manifest_format_version(observatory_root, 1)?;
        steps_executed.push(ProjectOpenRecoveryStep::CheckManifestFormatVersion);

        // Step 3 (`4-Q83`, `BS-R13`): compare persisted generation against observed branch/HEAD and
        // rebuild deterministically when inconsistent after an interruption.
        let (branch_ref, head_oid) = if let Some(runner) = git {
            let probe = runner.run(workspace_root, &["rev-parse", "--git-dir"], None, true);
            if probe.as_ref().is_ok_and(|out| out.success) {
                let branch = read_current_branch_name(runner, workspace_root)
                    .unwrap_or_else(|_| "HEAD".to_owned());
                let head = read_head_oid(runner, workspace_root)
                    .unwrap_or_else(|_| NEBULA_HEAD_OID_MARKER.to_owned());
                (branch, head)
            } else {
                ("main".to_owned(), NEBULA_HEAD_OID_MARKER.to_owned())
            }
        } else {
            ("main".to_owned(), NEBULA_HEAD_OID_MARKER.to_owned())
        };

        let [index_file, ..] =
            sky_index_artifact_paths(self.index_dir(), project_id).map_err(|_| {
                BranchSwitchError {
                    code: BranchSwitchErrorCode::IndexUnavailable,
                    message: "The Sky index is not ready.".to_owned(),
                }
            })?;
        let mut interruption_plan = InterruptionRecoveryPlan::AlreadyConsistent;
        let mut oldest_generation_created_at: Option<String> = None;
        if index_file.is_file() {
            let mut handle =
                open_sky_index(self.index_dir(), project_id).map_err(|_| BranchSwitchError {
                    code: BranchSwitchErrorCode::IndexUnavailable,
                    message: "The Sky index is not ready.".to_owned(),
                })?;
            if let Some(persisted) = handle.active_generation.clone() {
                let diff_readable = git.is_some_and(|runner| {
                    is_object_readable(runner, workspace_root, &persisted.head_oid)
                });
                interruption_plan = plan_interruption_recovery(
                    &persisted.branch_ref,
                    &persisted.head_oid,
                    &branch_ref,
                    &head_oid,
                    diff_readable,
                );
                if interruption_plan != InterruptionRecoveryPlan::AlreadyConsistent {
                    let unmerged = git
                        .and_then(|runner| read_unmerged_paths(runner, workspace_root).ok())
                        .unwrap_or_default();
                    let cause = SkyEventCause {
                        kind: SkyEventCauseKind::Reindex,
                        paths: Vec::new(),
                    };
                    let rebuilt = rebuild_index_isolating_invalid_stars(
                        &mut handle,
                        workspace_root,
                        &branch_ref,
                        &head_oid,
                        &cause,
                        &unmerged,
                        &HashMap::new(),
                        &[],
                    )
                    .map_err(|_| BranchSwitchError {
                        code: BranchSwitchErrorCode::IndexUnavailable,
                        message: "The Sky index is not ready.".to_owned(),
                    })?;
                    let canonical = workspace_root
                        .canonicalize()
                        .unwrap_or_else(|_| workspace_root.to_path_buf());
                    let _ = self.attach_synced_generation(
                        project_id,
                        canonical,
                        handle,
                        &rebuilt.generation,
                    );
                }
            }
        }
        steps_executed.push(ProjectOpenRecoveryStep::RecoverInterruptedIndex);

        // Step 4 (`4-Q83`): recover any un-emitted `4f` events into `ikore.db` before pruning.
        self.recover_project_events(project_id)
            .map_err(|error| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: error.error.message,
            })?;
        self.writer().flush();
        if index_file.is_file()
            && let Ok(mut handle) = open_sky_index(self.index_dir(), project_id)
        {
            let pinned = self.transport().pinned_generations(project_id);
            let _ = prune_retired_generations(&mut handle, &branch_ref, 2, &pinned);
            oldest_generation_created_at = oldest_retained_generation_created_at(&handle)
                .ok()
                .flatten();
        }
        steps_executed.push(ProjectOpenRecoveryStep::RecoverSkyEvents);

        // Step 5 (`4-Q83`, `4-Q80`): restore `HumanEditStore` for `(project, branch, HEAD)` and
        // clean up expired bound receipts (> 30 days) and stale human edit states.
        let mut expired_receipts_removed = 0usize;
        let mut stale_human_states_removed = 0usize;
        if let Ok(db) = ikore_terminal::history::open(self.db_path()) {
            let store = load_human_edit_state(&db, project_id, &branch_ref, &head_oid)
                .unwrap_or_else(|_| HumanEditStore::new());
            self.human_edits_map().insert(
                (project_id.to_owned(), branch_ref.clone(), head_oid.clone()),
                store,
            );
            expired_receipts_removed =
                cleanup_expired_publication_receipts(&db, project_id, Utc::now()).unwrap_or(0);
            stale_human_states_removed = cleanup_stale_human_edit_states(
                &db,
                project_id,
                &branch_ref,
                &head_oid,
                oldest_generation_created_at.as_deref(),
            )
            .unwrap_or(0);
        }
        steps_executed.push(ProjectOpenRecoveryStep::RestoreHumanEditStateAndCleanup);

        Ok(ProjectOpenRecoveryReport {
            steps_executed,
            manifest_version,
            branch_ref,
            head_oid,
            interruption_plan,
            expired_receipts_removed,
            stale_human_states_removed,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use chrono::{Duration as ChronoDuration, Utc};
    use ikore_sky::git_branch::{
        BranchSwitchErrorCode, InterruptionRecoveryPlan, PublicationReceipt, SystemGit,
        issue_publication_id,
    };
    use ikore_sky::human_edits::{
        HumanEditStore, default_human_edits_config, process_human_edit_with_store,
    };
    use ikore_sky::index::{EmbeddingProvider, IndexError};
    use ikore_sky::observatory::{ConstellationId, compute_star_base};
    use ikore_sky::search::HostSearchContext;
    use ikore_sky::tools::{
        ExecutionId, ExecutorSkyPolicy, ProposeStarItem, ProposeStarsRequest, SkyCapability,
        StepRegistration, sky_propose_stars,
    };
    use rusqlite::params;

    use super::*;
    use crate::persistence_service::{CreateProjectRequest, PersistenceService};
    use crate::sky_host::app::SkyApp;
    use crate::sky_host::listener::StepBinding;

    struct NoopEmbedder;
    impl EmbeddingProvider for NoopEmbedder {
        fn embed_batch(
            &mut self,
            inputs: &[String],
            _keep_alive: &str,
        ) -> Result<Vec<Vec<f32>>, IndexError> {
            Ok(inputs.iter().map(|_| vec![0.0; 4]).collect())
        }

        fn check_model_digest(&mut self) -> Result<String, IndexError> {
            Ok("sha256:test".to_owned())
        }
    }

    const CON_ID: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
    const STAR_ID: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";

    fn git_ok(repo: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .args([
                "-c",
                "user.name=Sky Test",
                "-c",
                "user.email=sky-test@example.test",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn write_file(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn valid_note(prose: &str) -> String {
        format!(
            "\
---
type: component
id: {CON_ID}
title: Order billing
region: src/billing
---
## Purpose

Calculates order totals cleanly.

## Stars

> [!star] {STAR_ID} · behavior
> {prose}
> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::total` · fp: `subtotal + shipping`
"
        )
    }

    fn seed_project() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        PersistenceService,
        String,
    ) {
        let data_dir = tempfile::tempdir().unwrap();
        let repo_dir = tempfile::tempdir().unwrap();
        git_ok(repo_dir.path(), &["init", "-b", "main"]);
        let prose = "Shipping is added to the subtotal when calculating an order total.";
        let callout = format!(
            "> [!star] {STAR_ID} · behavior\n> {prose}\n> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::total` · fp: `subtotal + shipping`"
        );
        let base = compute_star_base(&callout, &ConstellationId(CON_ID.to_owned()), "Stars");
        write_file(
            repo_dir.path(),
            "observatory/sky.toml",
            "format_version = 1\n",
        );
        write_file(
            repo_dir.path(),
            "observatory/billing/order.md",
            &valid_note(prose),
        );
        write_file(
            repo_dir.path(),
            &format!("observatory/.sky/stars/{STAR_ID}.md"),
            &format!("live {STAR_ID} {CON_ID} {} agent p1 p1\n", base.0),
        );
        write_file(
            repo_dir.path(),
            "src/billing/order.rs",
            "pub fn total(subtotal: i64, shipping: i64) -> i64 {\n    subtotal + shipping\n}\n",
        );
        git_ok(repo_dir.path(), &["add", "."]);
        git_ok(repo_dir.path(), &["commit", "-m", "Init billing"]);

        let service = PersistenceService::initialize(data_dir.path()).unwrap();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: repo_dir.path().to_string_lossy().into_owned(),
                name: Some("Git State Test".to_owned()),
            })
            .unwrap()
            .project;
        (data_dir, repo_dir, service, project.id)
    }

    #[test]
    fn human_edit_state_is_isolated_by_branch_and_head_and_cleanup_prunes_old_records() {
        let (_data, repo, service, project_id) = seed_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let oid_1 = git_ok(repo.path(), &["rev-parse", "HEAD"]);
        let preservation = app.preservation_dir(&project_id);

        // Seed valid baseline and record 1 human failure on `main@oid_1`.
        let mut store_main_1 = HumanEditStore::new();
        let he_cfg = default_human_edits_config();
        let mut embedder = NoopEmbedder;
        let _ = process_human_edit_with_store(
            &mut store_main_1,
            &project_id,
            repo.path(),
            "billing/order.md",
            &he_cfg,
            &mut embedder,
        )
        .unwrap();
        write_file(
            repo.path(),
            "observatory/billing/order.md",
            &valid_note("Broken human edit missing punctuation"),
        );
        let _ = process_human_edit_with_store(
            &mut store_main_1,
            &project_id,
            repo.path(),
            "billing/order.md",
            &he_cfg,
            &mut embedder,
        )
        .unwrap();
        let _ = preservation;
        assert_eq!(
            store_main_1.snapshot().constellations[0]
                .active_incidents
                .len(),
            1
        );

        app.save_project_human_edit_store(&project_id, "main", &oid_1, store_main_1)
            .unwrap();

        // Different branch and different HEAD must load clean empty stores (`4-Q80`).
        let loaded_same = app
            .load_project_human_edit_store(&project_id, "main", &oid_1)
            .unwrap();
        assert_eq!(
            loaded_same.snapshot().constellations[0]
                .active_incidents
                .len(),
            1
        );
        let loaded_other_branch = app
            .load_project_human_edit_store(&project_id, "feat/other", &oid_1)
            .unwrap();
        assert!(loaded_other_branch.snapshot().constellations.is_empty());
        let loaded_other_head = app
            .load_project_human_edit_store(&project_id, "main", "deadbeef")
            .unwrap();
        assert!(loaded_other_head.snapshot().constellations.is_empty());

        // Nebula marker `-` is accepted and preserved by stale-HEAD cleanup (`4-Q80`, `N26`).
        let db = service.connection().unwrap();
        save_human_edit_state(
            &db,
            &project_id,
            "nebula:docs",
            NEBULA_HEAD_OID_MARKER,
            &HumanEditStore::new(),
        )
        .unwrap();
        save_human_edit_state(&db, &project_id, "main", "old-oid", &HumanEditStore::new()).unwrap();
        db.execute(
            "UPDATE sky_human_edit_state SET updated_at = '2020-01-01T00:00:00.000Z'
             WHERE project_id = ?1 AND head_oid IN ('old-oid', '-')",
            [&project_id],
        )
        .unwrap();
        let removed_states = cleanup_stale_human_edit_states(
            &db,
            &project_id,
            "main",
            &oid_1,
            Some("2026-01-01T00:00:00.000Z"),
        )
        .unwrap();
        assert_eq!(removed_states, 1);
        let nebula_still_present: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM sky_human_edit_state WHERE project_id = ?1 AND head_oid = '-'",
                [&project_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(nebula_still_present, 1);

        // Bound receipts older than 30 days are cleaned up; recent bound & unbound stay (`4-Q80`).
        let old_pub = issue_publication_id();
        let recent_pub = issue_publication_id();
        let unbound_pub = issue_publication_id();
        for pub_id in [&old_pub, &recent_pub, &unbound_pub] {
            save_publication_receipt(
                &db,
                &PublicationReceipt {
                    publication_id: pub_id.clone(),
                    project_id: project_id.clone(),
                    branch_ref: "main".to_owned(),
                    base_oid: oid_1.clone(),
                    path_blobs: vec![(
                        "observatory/billing/order.md".to_owned(),
                        Some("abc".to_owned()),
                    )],
                },
            )
            .unwrap();
        }
        let now = Utc::now();
        let old_ts = (now - ChronoDuration::days(31))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string();
        let recent_ts = (now - ChronoDuration::days(5))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string();
        db.execute(
            "UPDATE sky_publication_receipts SET bound_commit_oid = 'c1', bound_at = ?2 WHERE publication_id = ?1",
            params![old_pub, old_ts],
        )
        .unwrap();
        db.execute(
            "UPDATE sky_publication_receipts SET bound_commit_oid = 'c2', bound_at = ?2 WHERE publication_id = ?1",
            params![recent_pub, recent_ts],
        )
        .unwrap();

        let removed_receipts = cleanup_expired_publication_receipts(&db, &project_id, now).unwrap();
        assert_eq!(removed_receipts, 1);
        assert!(load_publication_receipt(&db, &old_pub).unwrap().is_none());
        assert!(
            load_publication_receipt(&db, &recent_pub)
                .unwrap()
                .is_some()
        );
        assert!(
            load_publication_receipt(&db, &unbound_pub)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn open_project_sky_runs_exact_five_step_order_and_recovers_interrupted_branch_and_manifest() {
        let (_data, repo, service, project_id) = seed_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();

        // Simulate crash between `git switch` and reindexing: move checkout to `feat/reopen`.
        git_ok(repo.path(), &["checkout", "-b", "feat/reopen"]);
        git_ok(
            repo.path(),
            &["commit", "--allow-empty", "-m", "Moved head"],
        );
        let reopen_oid = git_ok(repo.path(), &["rev-parse", "HEAD"]);

        // Persist a HumanEditStore strictly for `(project_id, "feat/reopen", reopen_oid)`.
        let preservation = app.preservation_dir(&project_id);
        let mut seeded_store = HumanEditStore::new();
        let he_cfg = default_human_edits_config();
        let mut embedder = NoopEmbedder;
        let _ = process_human_edit_with_store(
            &mut seeded_store,
            &project_id,
            repo.path(),
            "billing/order.md",
            &he_cfg,
            &mut embedder,
        )
        .unwrap();
        app.save_project_human_edit_store(&project_id, "feat/reopen", &reopen_oid, seeded_store)
            .unwrap();
        app.human_edits_map().clear();

        let report = app
            .open_project_sky_with_runner(
                &project_id,
                repo.path(),
                &repo.path().join("observatory"),
                &preservation,
                Some(&SystemGit),
            )
            .expect("ordered project open recovery succeeds");
        assert_eq!(
            report.steps_executed,
            vec![
                ProjectOpenRecoveryStep::RecoverObservatoryJournals,
                ProjectOpenRecoveryStep::CheckManifestFormatVersion,
                ProjectOpenRecoveryStep::RecoverInterruptedIndex,
                ProjectOpenRecoveryStep::RecoverSkyEvents,
                ProjectOpenRecoveryStep::RestoreHumanEditStateAndCleanup,
            ]
        );
        assert_eq!(report.manifest_version, Some(1));
        assert_eq!(report.branch_ref, "feat/reopen");
        assert_eq!(report.head_oid, reopen_oid);
        assert_eq!(
            report.interruption_plan,
            InterruptionRecoveryPlan::IncrementalDiff
        );
        assert!(
            app.human_edits_map()
                .get(&(project_id.clone(), "feat/reopen".to_owned(), reopen_oid))
                .is_some_and(|s| !s.snapshot().constellations.is_empty()),
            "Step 5 must restore HumanEditStore for active (project, branch, HEAD)"
        );

        // Step 2 must fail closed on unsupported manifest version `format_version = 2` (`BS-R12`).
        write_file(repo.path(), "observatory/sky.toml", "format_version = 2\n");
        let err = app
            .open_project_sky_with_runner(
                &project_id,
                repo.path(),
                &repo.path().join("observatory"),
                &preservation,
                Some(&SystemGit),
            )
            .expect_err("format_version = 2 must fail closed during open_project_sky");
        assert_eq!(
            err.code,
            BranchSwitchErrorCode::UnsupportedObservatoryFormat
        );
    }

    #[test]
    fn publish_stage_persists_publication_receipt_with_filter_hashed_blobs() {
        let (_data, repo, service, project_id) = seed_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();
        let head_oid = git_ok(repo.path(), &["rev-parse", "HEAD"]);

        let exec = ExecutionId("pulsation:pub-receipt:serial".to_owned());
        let mut reg = StepRegistration::own_project(exec.clone(), &project_id, 5, 5);
        reg.pulse_id = Some("pulse_receipt".to_owned());
        let _tok = app
            .transport()
            .open_step(
                reg,
                StepBinding {
                    context: HostSearchContext {
                        project_id: project_id.clone(),
                        branch_ref: "main".to_owned(),
                        head_oid: head_oid.clone(),
                        execution_id: exec.0.clone(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "code".to_owned(),
                        host_context_only: false,
                        capabilities: vec![
                            SkyCapability::ReadStar,
                            SkyCapability::ProposeStarsUpsert(
                                ikore_sky::observatory::StarKind::Behavior,
                            ),
                        ],
                        query_limit: 5,
                        proposal_limit: 5,
                    },
                },
            )
            .unwrap();

        let binding = app.transport().tools().binding(&project_id).unwrap();
        let ctx = HostSearchContext {
            project_id: project_id.clone(),
            branch_ref: "main".to_owned(),
            head_oid: head_oid.clone(),
            execution_id: exec.0.clone(),
            active_feature_constellation: None,
            required_context_paths: Vec::new(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        };
        let policy = ExecutorSkyPolicy {
            executor_id: "code".to_owned(),
            host_context_only: false,
            capabilities: vec![
                SkyCapability::ReadStar,
                SkyCapability::ProposeStarsUpsert(ikore_sky::observatory::StarKind::Behavior),
            ],
            query_limit: 5,
            proposal_limit: 5,
        };
        let prop_res = sky_propose_stars(
            app.transport().tools(),
            &ctx,
            &policy,
            &ProposeStarsRequest {
                items: vec![ProposeStarItem::Upsert {
                    key: "add-tax".to_owned(),
                    constellation: ConstellationId(CON_ID.to_owned()),
                    heading: "Stars".to_owned(),
                    kind: ikore_sky::observatory::StarKind::Behavior,
                    text: "Order totals remain deterministic across repeated calculations."
                        .to_owned(),
                    coordinates: Some(ikore_sky::coordinates::CoordinateSpec::Concrete {
                        path: "src/billing/order.rs".to_owned(),
                        symbol: Some("crate::billing::order::total".to_owned()),
                        fp: "subtotal + shipping".to_owned(),
                    }),
                    also: Vec::new(),
                    lines: Vec::new(),
                    id: None,
                    base: None,
                }],
            },
            "pulse_receipt",
        );
        assert!(prop_res.is_ok(), "proposal accepted: {prop_res:?}");
        drop(binding);

        let (_src, report) = app.publish_stage(&project_id, repo.path(), &exec).unwrap();
        assert!(!report.published_paths.is_empty());

        let db = service.connection().unwrap();
        let receipts = load_unbound_publication_receipts(&db, &project_id, "main").unwrap();
        assert_eq!(receipts.len(), 1);
        let receipt = &receipts[0];
        assert_eq!(receipt.base_oid, head_oid);
        assert_eq!(receipt.path_blobs.len(), report.published_paths.len());
        for (path, maybe_blob) in &receipt.path_blobs {
            let expected_blob = git_ok(
                repo.path(),
                &["hash-object", &format!("--path={path}"), path],
            );
            assert_eq!(maybe_blob.as_deref(), Some(expected_blob.as_str()));
        }

        // `"Copy publication trailer"` returns exact single line without touching HEAD (`BS-R14`, `4-Q81`).
        let trailer = app
            .copy_publication_trailer(&receipt.publication_id)
            .unwrap();
        assert_eq!(
            trailer,
            format!("Ikore-Publication: {}", receipt.publication_id)
        );
        assert_eq!(git_ok(repo.path(), &["rev-parse", "HEAD"]), head_oid);
    }
}
