//! Explicit human review for blocked Observatory recovery journals (`OF-R11`, `4-Q22`).
//!
//! When crash recovery encounters a third revision on disk (or another blocker), automatic
//! recovery fails closed and keeps both the disk files and the journal intact. This module
//! exposes the Observatory-root-scoped review API shared by project checkouts and Nebulas:
//!
//! - [`JournalReviewAction::KeepCurrentFiles`] discards the journal and returns the affected
//!   Constellation paths so the host can run human-edit validation (`4-Q97`).
//! - [`JournalReviewAction::RestorePreviousVersion`] copies every modified on-disk target to the
//!   out-of-Git local preservation directory first, and only restores original bytes and removes
//!   the journal after every preservation copy succeeds.
//!
//! There is intentionally no action to complete an interrupted publication (`4-Q22`).

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{
    ObservatoryError, RECOVERY_JOURNAL_FORMAT_VERSION, RecoveryJournal, RecoveryOperationKind,
    RecoveryPhase, RecoveryTarget, canonical_path_sha256, check_bytes_no_secrets, checkout_guard,
    decode_lower_hex, ensure_sky_recovery_dir_safe, is_lower_sha256_hex,
    is_symlink_or_reparse_point, observatory_io_error, read_optional_file_bytes,
    resolve_recovery_target, write_file_atomically,
};

/// Ownership scope of an Observatory root, allowing UI surfaces to distinguish a code project
/// from a Nebula (`4-Q22`, Feature 30).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ObservatoryScope {
    Project,
    Nebula {
        nebula_id: String,
        name: Option<String>,
    },
}

/// Observed state of one journal target on disk during blocked-journal review (`4-Q22`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryTargetDiskState {
    MatchesOriginal,
    MatchesTarget,
    ThirdRevision,
    Missing,
    Unreadable,
}

impl RecoveryTargetDiskState {
    /// Plain-English label shown in the journal review panel.
    pub const fn label(self) -> &'static str {
        match self {
            Self::MatchesOriginal => "matches previous version",
            Self::MatchesTarget => "matches interrupted write",
            Self::ThirdRevision => "modified independently (third revision)",
            Self::Missing => "missing on disk",
            Self::Unreadable => "unreadable or blocked path",
        }
    }
}

/// One file entry inside a blocked recovery journal (`4-Q22`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedJournalTarget {
    pub display_path: String,
    pub constellation_relative_path: Option<String>,
    pub disk_state: RecoveryTargetDiskState,
    pub original_present: bool,
}

/// Summary of a recovery journal waiting for explicit human resolution (`4-Q22`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedRecoveryJournal {
    pub tx_id: String,
    pub file_name: String,
    pub operation_kind: Option<String>,
    pub phase: Option<String>,
    pub blocked_reason: String,
    pub can_restore_previous: bool,
    pub targets: Vec<BlockedJournalTarget>,
}

/// The only two human actions allowed for a blocked recovery journal (`4-Q22`).
///
/// Completing an interrupted publication is intentionally disallowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalReviewAction {
    KeepCurrentFiles,
    RestorePreviousVersion,
}

/// Result of resolving a blocked recovery journal (`4-Q22`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalReviewOutcome {
    pub tx_id: String,
    pub action: JournalReviewAction,
    /// Constellation paths (relative to `observatory_root`) that exist on disk and must be routed
    /// to human-edit validation when [`JournalReviewAction::KeepCurrentFiles`] is chosen (`4-Q97`).
    pub constellations_for_human_validation: Vec<String>,
    /// Files copied to `local_preservation_dir` before restoring originals.
    pub preserved_files: Vec<PathBuf>,
    /// Target paths restored to their original pre-journal state.
    pub restored_targets: Vec<String>,
}

fn operation_kind_label(kind: RecoveryOperationKind) -> &'static str {
    match kind {
        RecoveryOperationKind::ObservatoryPublish => "observatory_publish",
        RecoveryOperationKind::ObservatoryDelete => "observatory_delete",
        RecoveryOperationKind::HumanEditProcess => "human_edit_process",
        RecoveryOperationKind::HumanEditApply => "human_edit_apply",
        RecoveryOperationKind::HumanEditRevert => "human_edit_revert",
        RecoveryOperationKind::HumanEditReconcile => "human_edit_reconcile",
    }
}

fn phase_label(phase: RecoveryPhase) -> &'static str {
    match phase {
        RecoveryPhase::Preparing => "preparing",
        RecoveryPhase::Committing => "committing",
        RecoveryPhase::RollingBack => "rolling_back",
    }
}

fn target_display_info(target: &RecoveryTarget) -> (String, Option<String>) {
    match target {
        RecoveryTarget::ConstellationNote { relative_path } => {
            (relative_path.clone(), Some(relative_path.clone()))
        }
        RecoveryTarget::StarMetadata { star_id } => (format!(".sky/stars/{}.md", star_id.0), None),
        RecoveryTarget::LocalPreservation { file_name, .. } => {
            (format!("local-preservation/{file_name}"), None)
        }
    }
}

fn sanitize_filename_segment(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.chars().take(80).collect()
    }
}

fn find_git_root(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .map(Path::to_path_buf)
}

fn validate_and_prepare_preservation_dir(
    observatory_root: &Path,
    local_preservation_dir: &Path,
) -> Result<PathBuf, ObservatoryError> {
    if local_preservation_dir.as_os_str().is_empty() {
        return Err(observatory_io_error());
    }
    // Reject symlinks anywhere along the existing prefix of `local_preservation_dir`.
    for ancestor in local_preservation_dir.ancestors() {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(meta) => {
                if is_symlink_or_reparse_point(&meta) {
                    return Err(observatory_io_error());
                }
                if ancestor == local_preservation_dir && !meta.is_dir() {
                    return Err(observatory_io_error());
                }
                break;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err(observatory_io_error()),
        }
    }

    fs::create_dir_all(local_preservation_dir).map_err(|_| observatory_io_error())?;

    let meta = fs::symlink_metadata(local_preservation_dir).map_err(|_| observatory_io_error())?;
    if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
        return Err(observatory_io_error());
    }

    let obs_canon = fs::canonicalize(observatory_root).map_err(|_| observatory_io_error())?;
    let pres_canon =
        fs::canonicalize(local_preservation_dir).map_err(|_| observatory_io_error())?;
    if pres_canon.starts_with(&obs_canon) {
        return Err(observatory_io_error());
    }
    if let Some(git_root) = find_git_root(observatory_root)
        && let Ok(git_root_canon) = fs::canonicalize(&git_root)
        && pres_canon.starts_with(&git_root_canon)
    {
        return Err(observatory_io_error());
    }

    Ok(pres_canon)
}

fn list_journal_files(observatory_root: &Path) -> Result<Vec<(String, PathBuf)>, ObservatoryError> {
    let recovery_dir = observatory_root.join(".sky").join("recovery");
    match fs::symlink_metadata(&recovery_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(observatory_io_error());
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(observatory_io_error()),
    }
    ensure_sky_recovery_dir_safe(observatory_root)?;

    let mut files = Vec::new();
    let entries = fs::read_dir(&recovery_dir).map_err(|_| observatory_io_error())?;
    for entry in entries {
        let entry = entry.map_err(|_| observatory_io_error())?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| observatory_io_error())?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Err(observatory_io_error());
        };
        if name == ".gitignore" || name.starts_with(".sky-tmp-") {
            continue;
        }
        if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
            return Err(observatory_io_error());
        }
        if name.ends_with(".json") {
            files.push((name, path));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// Lists all recovery journals under `observatory_root/.sky/recovery/` that cannot be recovered
/// automatically and require explicit human review (`4-Q22`).
///
/// Accepts `observatory_root` directly so the same API serves code projects
/// (`<checkout>/observatory`) and Nebulas (`<app_data>/nebulas/<id>/observatory`).
pub fn list_blocked_recovery_journals(
    observatory_root: &Path,
    authorized_preservation_dir: Option<&Path>,
) -> Result<Vec<BlockedRecoveryJournal>, ObservatoryError> {
    match fs::symlink_metadata(observatory_root) {
        Ok(meta) if !is_symlink_or_reparse_point(&meta) && meta.is_dir() => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        _ => return Err(observatory_io_error()),
    }

    let files = list_journal_files(observatory_root)?;
    if files.is_empty() {
        return Ok(Vec::new());
    }

    let expected_obs_hash = canonical_path_sha256(observatory_root)?;
    let mut blocked = Vec::new();

    for (file_name, path) in files {
        let fallback_tx = file_name
            .strip_suffix(".json")
            .unwrap_or(&file_name)
            .to_owned();
        let Ok(bytes) = fs::read(&path) else {
            blocked.push(BlockedRecoveryJournal {
                tx_id: fallback_tx,
                file_name,
                operation_kind: None,
                phase: None,
                blocked_reason: "The recovery journal could not be read from disk.".to_owned(),
                can_restore_previous: false,
                targets: Vec::new(),
            });
            continue;
        };
        let Ok(journal) = serde_json::from_slice::<RecoveryJournal>(&bytes) else {
            blocked.push(BlockedRecoveryJournal {
                tx_id: fallback_tx,
                file_name,
                operation_kind: None,
                phase: None,
                blocked_reason: "The recovery journal is malformed and cannot be replayed."
                    .to_owned(),
                can_restore_previous: false,
                targets: Vec::new(),
            });
            continue;
        };

        let tx_id = if journal.tx_id.trim().is_empty() {
            fallback_tx
        } else {
            journal.tx_id.clone()
        };
        let op_kind_str = Some(operation_kind_label(journal.operation_kind).to_owned());
        let phase_str = Some(phase_label(journal.phase).to_owned());

        if journal.format_version != RECOVERY_JOURNAL_FORMAT_VERSION
            || journal.operations.is_empty()
            || !is_lower_sha256_hex(&journal.observatory_root_sha256)
            || journal.observatory_root_sha256 != expected_obs_hash
        {
            blocked.push(BlockedRecoveryJournal {
                tx_id,
                file_name,
                operation_kind: op_kind_str,
                phase: phase_str,
                blocked_reason:
                    "The recovery journal does not match this Observatory root or format version."
                        .to_owned(),
                can_restore_previous: false,
                targets: Vec::new(),
            });
            continue;
        }

        let mut targets = Vec::with_capacity(journal.operations.len());
        let mut seen_paths = HashSet::with_capacity(journal.operations.len());
        let mut has_blocker = false;
        let mut can_restore = true;
        let mut has_third_revision = false;
        let mut has_missing = false;
        let mut has_unreadable = false;

        for op in &journal.operations {
            let (display_path, constellation_relative_path) = target_display_info(&op.target);
            let original_present = op.original_bytes_hex.is_some();

            let resolved = resolve_recovery_target(
                observatory_root,
                journal.operation_kind,
                &op.target,
                authorized_preservation_dir,
            );
            let original_decoded = match &op.original_bytes_hex {
                Some(hex) => decode_lower_hex(hex).map(Some),
                None => Ok(None),
            };
            let target_decoded = decode_lower_hex(&op.target_bytes_hex);

            let (resolved_path, orig_opt, target_bytes) =
                match (resolved, original_decoded, target_decoded) {
                    (Ok(path), Ok(orig), Ok(target)) => {
                        let secrets_ok = orig
                            .as_deref()
                            .is_none_or(|b| check_bytes_no_secrets(b).is_ok())
                            && check_bytes_no_secrets(&target).is_ok();
                        if !secrets_ok || !seen_paths.insert(path.clone()) {
                            has_blocker = true;
                            can_restore = false;
                            has_unreadable = true;
                            targets.push(BlockedJournalTarget {
                                display_path,
                                constellation_relative_path,
                                disk_state: RecoveryTargetDiskState::Unreadable,
                                original_present,
                            });
                            continue;
                        }
                        (path, orig, target)
                    }
                    _ => {
                        has_blocker = true;
                        can_restore = false;
                        has_unreadable = true;
                        targets.push(BlockedJournalTarget {
                            display_path,
                            constellation_relative_path,
                            disk_state: RecoveryTargetDiskState::Unreadable,
                            original_present,
                        });
                        continue;
                    }
                };

            let disk_state = match read_optional_file_bytes(&resolved_path) {
                Ok(current) => {
                    if current.as_deref() == orig_opt.as_deref() {
                        RecoveryTargetDiskState::MatchesOriginal
                    } else if current.as_deref() == Some(target_bytes.as_slice()) {
                        RecoveryTargetDiskState::MatchesTarget
                    } else if current.is_none() {
                        has_blocker = true;
                        has_missing = true;
                        RecoveryTargetDiskState::Missing
                    } else {
                        has_blocker = true;
                        has_third_revision = true;
                        RecoveryTargetDiskState::ThirdRevision
                    }
                }
                Err(_) => {
                    has_blocker = true;
                    can_restore = false;
                    has_unreadable = true;
                    RecoveryTargetDiskState::Unreadable
                }
            };

            targets.push(BlockedJournalTarget {
                display_path,
                constellation_relative_path,
                disk_state,
                original_present,
            });
        }

        if has_blocker {
            let blocked_reason = if has_third_revision {
                "One or more files changed independently on disk after an interrupted write."
            } else if has_missing {
                "One or more targets referenced by the recovery journal are missing on disk."
            } else if has_unreadable {
                "One or more targets in the recovery journal could not be verified safely."
            } else {
                "Automatic recovery stopped so your disk files would not be overwritten."
            };
            blocked.push(BlockedRecoveryJournal {
                tx_id,
                file_name,
                operation_kind: op_kind_str,
                phase: phase_str,
                blocked_reason: blocked_reason.to_owned(),
                can_restore_previous: can_restore,
                targets,
            });
        }
    }

    Ok(blocked)
}

/// Resolves one blocked recovery journal under `observatory_root` using one of the two allowed
/// human decisions (`4-Q22`).
///
/// - [`JournalReviewAction::KeepCurrentFiles`] removes the journal without touching disk files
///   and returns the affected Constellation paths for human-edit validation (`4-Q97`).
/// - [`JournalReviewAction::RestorePreviousVersion`] copies all modified disk versions into
///   `local_preservation_dir` (strictly outside Git and outside `observatory_root`) before
///   restoring any original file. If any preservation copy fails, nothing is restored and the
///   journal stays on disk.
pub fn resolve_blocked_recovery_journal(
    observatory_root: &Path,
    local_preservation_dir: &Path,
    tx_id: &str,
    action: JournalReviewAction,
) -> Result<JournalReviewOutcome, ObservatoryError> {
    if tx_id.trim().is_empty() || tx_id.contains(['/', '\\', ':', '\0']) || tx_id.contains("..") {
        return Err(observatory_io_error());
    }

    let guard_root = observatory_root.parent().unwrap_or(observatory_root);
    let lock = checkout_guard(guard_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    match fs::symlink_metadata(observatory_root) {
        Ok(meta) if !is_symlink_or_reparse_point(&meta) && meta.is_dir() => {}
        _ => return Err(observatory_io_error()),
    }

    let files = list_journal_files(observatory_root)?;
    let mut matched: Option<(PathBuf, Option<RecoveryJournal>)> = None;
    for (file_name, path) in files {
        let stem = file_name.strip_suffix(".json").unwrap_or(&file_name);
        let parsed = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<RecoveryJournal>(&bytes).ok());
        let matches_tx = parsed
            .as_ref()
            .is_some_and(|journal| journal.tx_id == tx_id)
            || stem == tx_id;
        if matches_tx {
            matched = Some((path, parsed));
            break;
        }
    }

    let Some((journal_path, parsed_journal)) = matched else {
        return Err(observatory_io_error());
    };

    match action {
        JournalReviewAction::KeepCurrentFiles => {
            let mut constellations = Vec::new();
            let mut seen = HashSet::new();
            if let Some(journal) = &parsed_journal {
                for op in &journal.operations {
                    if let RecoveryTarget::ConstellationNote { relative_path } = &op.target
                        && seen.insert(relative_path.clone())
                        && let Ok(resolved) = resolve_recovery_target(
                            observatory_root,
                            journal.operation_kind,
                            &op.target,
                            None,
                        )
                        && matches!(fs::symlink_metadata(&resolved), Ok(meta) if !is_symlink_or_reparse_point(&meta) && meta.is_file())
                    {
                        constellations.push(relative_path.clone());
                    }
                }
            }
            fs::remove_file(&journal_path).map_err(|_| observatory_io_error())?;
            Ok(JournalReviewOutcome {
                tx_id: tx_id.to_owned(),
                action,
                constellations_for_human_validation: constellations,
                preserved_files: Vec::new(),
                restored_targets: Vec::new(),
            })
        }
        JournalReviewAction::RestorePreviousVersion => {
            let Some(journal) = parsed_journal else {
                return Err(observatory_io_error());
            };
            let expected_obs_hash = canonical_path_sha256(observatory_root)?;
            if journal.format_version != RECOVERY_JOURNAL_FORMAT_VERSION
                || journal.operations.is_empty()
                || !is_lower_sha256_hex(&journal.observatory_root_sha256)
                || journal.observatory_root_sha256 != expected_obs_hash
            {
                return Err(observatory_io_error());
            }

            let preservation_root =
                validate_and_prepare_preservation_dir(observatory_root, local_preservation_dir)?;

            struct DecodedRestoreOp {
                display_path: String,
                resolved_path: PathBuf,
                original: Option<Vec<u8>>,
                current: Option<Vec<u8>>,
            }

            let mut ops = Vec::with_capacity(journal.operations.len());
            let mut seen_paths = HashSet::with_capacity(journal.operations.len());
            for op in &journal.operations {
                let (display_path, _) = target_display_info(&op.target);
                let resolved_path = resolve_recovery_target(
                    observatory_root,
                    journal.operation_kind,
                    &op.target,
                    Some(&preservation_root),
                )?;
                if !seen_paths.insert(resolved_path.clone()) {
                    return Err(observatory_io_error());
                }
                let original = match &op.original_bytes_hex {
                    Some(hex) => Some(decode_lower_hex(hex)?),
                    None => None,
                };
                let target = decode_lower_hex(&op.target_bytes_hex)?;
                if let Some(orig_bytes) = &original {
                    check_bytes_no_secrets(orig_bytes).map_err(|_| observatory_io_error())?;
                }
                check_bytes_no_secrets(&target).map_err(|_| observatory_io_error())?;
                let current = read_optional_file_bytes(&resolved_path)?;
                ops.push(DecodedRestoreOp {
                    display_path,
                    resolved_path,
                    original,
                    current,
                });
            }

            // Phase 1 (4-Q22): copy every modified on-disk version into the out-of-Git local
            // preservation folder BEFORE modifying or restoring any Observatory target. If any
            // preservation copy fails, nothing is restored and the journal remains on disk.
            let tx_dir = preservation_root.join(format!(
                "journal-review-{}",
                sanitize_filename_segment(tx_id, "tx")
            ));
            let mut preserved_files = Vec::new();
            for (idx, op) in ops.iter().enumerate() {
                if op.current.as_deref() == op.original.as_deref() {
                    continue;
                }
                let Some(current_bytes) = op.current.as_deref() else {
                    continue;
                };
                // HE-R10 + 4-Q22: protected content must never leave the local checkout into a
                // preservation copy. Failing here aborts restore and preserves the local file and
                // journal intact.
                check_bytes_no_secrets(current_bytes)?;

                fs::create_dir_all(&tx_dir).map_err(|_| observatory_io_error())?;
                let tx_dir_meta =
                    fs::symlink_metadata(&tx_dir).map_err(|_| observatory_io_error())?;
                if is_symlink_or_reparse_point(&tx_dir_meta) || !tx_dir_meta.is_dir() {
                    return Err(observatory_io_error());
                }

                let file_name = format!(
                    "{idx:03}-{}",
                    sanitize_filename_segment(&op.display_path, "target.md")
                );
                let preserve_path = tx_dir.join(file_name);
                if let Ok(meta) = fs::symlink_metadata(&preserve_path)
                    && (is_symlink_or_reparse_point(&meta) || !meta.is_file())
                {
                    return Err(observatory_io_error());
                }
                write_file_atomically(&preserve_path, current_bytes)?;
                preserved_files.push(preserve_path);
            }

            // Verify every preservation copy is readable on disk and no target changed while copying.
            for preserved in &preserved_files {
                if !preserved.is_file() {
                    return Err(observatory_io_error());
                }
            }
            for op in &ops {
                if read_optional_file_bytes(&op.resolved_path)? != op.current {
                    return Err(observatory_io_error());
                }
            }

            // Phase 2: restore every target to its original pre-journal state, then discard journal.
            let mut restored_targets = Vec::new();
            for op in ops.iter().rev() {
                if op.current.as_deref() == op.original.as_deref() {
                    continue;
                }
                match &op.original {
                    Some(orig_bytes) => {
                        if let Some(parent) = op.resolved_path.parent() {
                            fs::create_dir_all(parent).map_err(|_| observatory_io_error())?;
                        }
                        write_file_atomically(&op.resolved_path, orig_bytes)?;
                    }
                    None => match fs::remove_file(&op.resolved_path) {
                        Ok(()) => {}
                        Err(err) if err.kind() == ErrorKind::NotFound => {}
                        Err(_) => return Err(observatory_io_error()),
                    },
                }
                restored_targets.push(op.display_path.clone());
            }
            restored_targets.reverse();

            fs::remove_file(&journal_path).map_err(|_| observatory_io_error())?;
            Ok(JournalReviewOutcome {
                tx_id: tx_id.to_owned(),
                action,
                constellations_for_human_validation: Vec::new(),
                preserved_files,
                restored_targets,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observatory::{
        ObservatoryErrorCode, RecoveryFileOp, StarId,
        recover_observatory_root_with_preservation_root,
    };

    fn hex_bytes(bytes: &[u8]) -> String {
        ikore_text_policy::lower_hex(bytes)
    }

    fn seed_blocked_journal_observatory(
        observatory_root: &Path,
        tx_id: &str,
        original_note: &str,
        target_note: &str,
        third_revision_note: &str,
    ) -> (PathBuf, PathBuf, PathBuf) {
        fs::create_dir_all(observatory_root.join("billing")).unwrap();
        fs::create_dir_all(observatory_root.join(".sky/stars")).unwrap();
        fs::create_dir_all(observatory_root.join(".sky/recovery")).unwrap();
        fs::write(observatory_root.join("sky.toml"), b"format_version = 1\n").unwrap();
        fs::write(observatory_root.join(".sky/recovery/.gitignore"), b"*\n").unwrap();

        let note_path = observatory_root.join("billing/order.md");
        let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let meta_path = observatory_root
            .join(".sky/stars")
            .join(format!("{}.md", star_id.0));

        let orig_meta = b"live star_01JDXK3M9Q7Z4V8B2N6C5T1R0B con_01JDXK3M9Q7Z4V8B2N6C5T1R0A 0000000000000000000000000000000000000000000000000000000000000001 agent pulse_a pulse_a\n";
        let target_meta = b"live star_01JDXK3M9Q7Z4V8B2N6C5T1R0B con_01JDXK3M9Q7Z4V8B2N6C5T1R0A 0000000000000000000000000000000000000000000000000000000000000002 agent pulse_b pulse_b\n";

        // Disk currently has the third revision on the note and the target metadata on disk.
        fs::write(&note_path, third_revision_note.as_bytes()).unwrap();
        fs::write(&meta_path, target_meta).unwrap();

        let journal = RecoveryJournal {
            format_version: RECOVERY_JOURNAL_FORMAT_VERSION,
            tx_id: tx_id.to_owned(),
            observatory_root_sha256: canonical_path_sha256(observatory_root).unwrap(),
            operation_kind: RecoveryOperationKind::ObservatoryPublish,
            phase: RecoveryPhase::Committing,
            operations: vec![
                RecoveryFileOp {
                    target: RecoveryTarget::ConstellationNote {
                        relative_path: "billing/order.md".to_owned(),
                    },
                    original_bytes_hex: Some(hex_bytes(original_note.as_bytes())),
                    target_bytes_hex: hex_bytes(target_note.as_bytes()),
                },
                RecoveryFileOp {
                    target: RecoveryTarget::StarMetadata { star_id },
                    original_bytes_hex: Some(hex_bytes(orig_meta)),
                    target_bytes_hex: hex_bytes(target_meta),
                },
            ],
        };
        let journal_path = observatory_root
            .join(".sky/recovery")
            .join(format!("{tx_id}.json"));
        fs::write(&journal_path, serde_json::to_vec(&journal).unwrap()).unwrap();
        (note_path, meta_path, journal_path)
    }

    #[test]
    fn keep_current_files_discards_journal_preserves_third_revision_and_returns_constellations() {
        let root = tempfile::tempdir().unwrap();
        let preserve = tempfile::tempdir().unwrap();
        let obs = root.path().join("observatory");
        let (note_path, _meta_path, journal_path) = seed_blocked_journal_observatory(
            &obs,
            "tx-keep-01",
            "Original note content.\n",
            "Target published content.\n",
            "Human third revision content.\n",
        );

        // Automatic recovery must fail closed and leave the journal in place.
        let auto_err = recover_observatory_root_with_preservation_root(&obs, preserve.path())
            .expect_err("third revision must block automatic recovery");
        assert_eq!(auto_err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert!(journal_path.is_file());

        let blocked = list_blocked_recovery_journals(&obs, Some(preserve.path())).unwrap();
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].tx_id, "tx-keep-01");
        assert!(blocked[0].can_restore_previous);
        assert_eq!(blocked[0].targets.len(), 2);
        assert_eq!(
            blocked[0].targets[0].disk_state,
            RecoveryTargetDiskState::ThirdRevision
        );
        assert_eq!(
            blocked[0].targets[1].disk_state,
            RecoveryTargetDiskState::MatchesTarget
        );

        let outcome = resolve_blocked_recovery_journal(
            &obs,
            preserve.path(),
            "tx-keep-01",
            JournalReviewAction::KeepCurrentFiles,
        )
        .unwrap();
        assert_eq!(outcome.action, JournalReviewAction::KeepCurrentFiles);
        assert_eq!(
            outcome.constellations_for_human_validation,
            vec!["billing/order.md".to_owned()]
        );
        assert!(outcome.preserved_files.is_empty());
        assert!(outcome.restored_targets.is_empty());
        assert!(!journal_path.exists(), "journal must be discarded");
        assert_eq!(
            fs::read_to_string(&note_path).unwrap(),
            "Human third revision content.\n",
            "third revision on disk must remain untouched"
        );
        assert!(
            list_blocked_recovery_journals(&obs, Some(preserve.path()))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn restore_previous_version_preserves_third_revision_out_of_git_before_restoring_originals() {
        let project_root = tempfile::tempdir().unwrap();
        let preserve = tempfile::tempdir().unwrap();
        // Simulate a Git checkout root to verify out-of-Git enforcement.
        fs::create_dir_all(project_root.path().join(".git")).unwrap();
        let obs = project_root.path().join("observatory");
        let (note_path, meta_path, journal_path) = seed_blocked_journal_observatory(
            &obs,
            "tx-restore-01",
            "Original note content.\n",
            "Target published content.\n",
            "Human third revision content.\n",
        );

        // Attempting to preserve inside the Git checkout must fail without touching disk or journal.
        let in_git_preserve = project_root.path().join("inside-git-preserve");
        let in_git_err = resolve_blocked_recovery_journal(
            &obs,
            &in_git_preserve,
            "tx-restore-01",
            JournalReviewAction::RestorePreviousVersion,
        )
        .expect_err("preservation directory inside Git checkout must be rejected");
        assert_eq!(in_git_err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert!(journal_path.is_file());
        assert_eq!(
            fs::read_to_string(&note_path).unwrap(),
            "Human third revision content.\n"
        );

        // With an out-of-Git preservation folder, third revision is copied first and originals are restored.
        let outcome = resolve_blocked_recovery_journal(
            &obs,
            preserve.path(),
            "tx-restore-01",
            JournalReviewAction::RestorePreviousVersion,
        )
        .unwrap();
        assert_eq!(outcome.action, JournalReviewAction::RestorePreviousVersion);
        assert!(
            !journal_path.exists(),
            "journal must be removed after restore"
        );
        assert_eq!(
            fs::read_to_string(&note_path).unwrap(),
            "Original note content.\n"
        );
        assert!(
            fs::read_to_string(&meta_path)
                .unwrap()
                .contains("pulse_a pulse_a"),
            "metadata must be restored to original pre-journal bytes"
        );
        assert_eq!(outcome.preserved_files.len(), 2);
        let preserved_note = outcome
            .preserved_files
            .iter()
            .find(|p| p.to_string_lossy().contains("order.md"))
            .expect("third revision note must be preserved");
        assert!(preserved_note.starts_with(fs::canonicalize(preserve.path()).unwrap()));
        assert_eq!(
            fs::read_to_string(preserved_note).unwrap(),
            "Human third revision content.\n"
        );
    }

    #[test]
    fn restore_previous_version_aborts_without_restoring_when_preservation_copy_fails() {
        let root = tempfile::tempdir().unwrap();
        let blocker_parent = tempfile::tempdir().unwrap();
        let obs = root.path().join("observatory");
        let (note_path, meta_path, journal_path) = seed_blocked_journal_observatory(
            &obs,
            "tx-fail-preserve",
            "Original note content.\n",
            "Target published content.\n",
            "Human third revision must never be lost.\n",
        );
        let meta_before = fs::read(&meta_path).unwrap();

        // Case 1: preservation path is a regular file so creating preservation directory fails.
        let file_blocking_dir = blocker_parent.path().join("not-a-directory");
        fs::write(&file_blocking_dir, b"blocking file").unwrap();
        let err = resolve_blocked_recovery_journal(
            &obs,
            &file_blocking_dir,
            "tx-fail-preserve",
            JournalReviewAction::RestorePreviousVersion,
        )
        .expect_err("preservation copy failure must abort restore");
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert!(journal_path.is_file(), "journal must stay on disk");
        assert_eq!(
            fs::read_to_string(&note_path).unwrap(),
            "Human third revision must never be lost.\n",
            "third revision must remain untouched"
        );
        assert_eq!(
            fs::read(&meta_path).unwrap(),
            meta_before,
            "metadata must remain untouched"
        );

        // Case 2: real write failure inside the preservation directory (pre-existing directory at
        // the destination file path prevents copying the second target after the first).
        let blocked_target_preserve = tempfile::tempdir().unwrap();
        let conflict_dir = blocked_target_preserve
            .path()
            .join("journal-review-tx-fail-preserve")
            .join("000-billing_order.md");
        fs::create_dir_all(&conflict_dir).unwrap();
        let err2 = resolve_blocked_recovery_journal(
            &obs,
            blocked_target_preserve.path(),
            "tx-fail-preserve",
            JournalReviewAction::RestorePreviousVersion,
        )
        .expect_err("blocked preservation target must abort restore");
        assert_eq!(err2.code, ObservatoryErrorCode::ObservatoryIoError);
        assert!(journal_path.is_file(), "journal must stay on disk");
        assert_eq!(
            fs::read_to_string(&note_path).unwrap(),
            "Human third revision must never be lost.\n"
        );
        assert_eq!(fs::read(&meta_path).unwrap(), meta_before);
    }

    #[test]
    fn blocked_journal_review_works_for_nebula_observatory_root_without_git() {
        let app_data = tempfile::tempdir().unwrap();
        let preserve = tempfile::tempdir().unwrap();
        let nebula_obs = app_data.path().join("nebulas/nebula-docs/observatory");
        let (note_path, _meta_path, journal_path) = seed_blocked_journal_observatory(
            &nebula_obs,
            "tx-nebula-01",
            "Nebula original.\n",
            "Nebula target.\n",
            "Nebula third revision.\n",
        );

        let blocked = list_blocked_recovery_journals(&nebula_obs, Some(preserve.path())).unwrap();
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].tx_id, "tx-nebula-01");

        let outcome = resolve_blocked_recovery_journal(
            &nebula_obs,
            preserve.path(),
            "tx-nebula-01",
            JournalReviewAction::RestorePreviousVersion,
        )
        .unwrap();
        assert!(!journal_path.exists());
        assert_eq!(
            fs::read_to_string(&note_path).unwrap(),
            "Nebula original.\n"
        );
        assert!(outcome.preserved_files.iter().any(|p| {
            fs::read_to_string(p)
                .map(|text| text == "Nebula third revision.\n")
                .unwrap_or(false)
        }));
    }
}
