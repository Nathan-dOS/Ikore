//! Feature 28 `F28-Q58`: human *"Edit and approve"* for the default `Implementation`
//! pipeline after automatic return-loop exhaustion (`loop_exhausted`).
//!
//! Lets the developer inspect and edit staged candidate files in
//! `<data_dir>/stage_candidates/<execution_id>/reconstructed/`, runs the project's
//! deterministic host validation checks (frozen execution context first, falling back to
//! `project_validation_profiles`) with **zero model calls**, keeps staged edits untouched
//! without touching `write_history` or the live checkout if required checks fail, and ONLY
//! after every required deterministic check passes publishes the approved files into the
//! workspace checkout with `author_kind = 'developer'` in `write_history`, marks
//! `stage_executions.status = 'accepted'`, approves the checkpoint, and completes the
//! pulsation cleanly (never stranding it in `running`).

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::composition_persistence::composition_invalid;
use super::{
    CheckpointStatus, PersistenceService, PersistenceServiceError, PulsationStage, PulsationStatus,
};
use crate::orchestration::composition::validation::candidate::materialize_candidate;
use crate::orchestration::composition::validation::profile::{
    ProfileOrigin, ValidationProfileSnapshot, resolve_profile,
};
use crate::orchestration::composition::validation::runner::{ReceiptContext, run_check};
use crate::orchestration::composition::{self as comp, RelPath, Sha256Hex, ValidationReceiptV1};

/// One file currently present in a staged `Implementation` candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedCandidateFile {
    pub relative_path: String,
    pub content: String,
    pub sha256: String,
    /// `"agent"` or `"developer"` (`F28-Q58`).
    pub author_kind: String,
}

/// One developer edit applied to a staged candidate file (`F28-Q58`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedFileEdit {
    pub relative_path: String,
    pub content: String,
}

/// Request to edit a staged candidate and submit it to deterministic host checks (`F28-Q58`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditAndApproveStagedCandidateRequest {
    pub checkpoint_id: String,
    pub expected_state_version: u64,
    pub command_id: String,
    pub edits: Vec<StagedFileEdit>,
}

/// Result of deterministic host re-verification after human editing of a staged candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum EditAndApproveStagedCandidateOutcome {
    /// Every required deterministic check passed with zero model calls; staged files published
    /// to workspace with developer authorship and checkpoint approved.
    Approved {
        checkpoint_id: String,
        pulsation_id: String,
        execution_id: String,
        edited_paths: Vec<String>,
        receipts: Vec<ValidationReceiptV1>,
        zero_model_calls: bool,
    },
    /// One or more required checks failed; edits remain staged and workspace/`write_history` stay clean.
    ChecksFailed {
        checkpoint_id: String,
        execution_id: String,
        edited_paths: Vec<String>,
        findings: Vec<String>,
        receipts: Vec<ValidationReceiptV1>,
        zero_model_calls: bool,
    },
}

fn validate_safe_execution_id(raw: &str) -> Result<&str, PersistenceServiceError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(PersistenceServiceError::Validation(
            "Invalid executionId for staged candidate path.".into(),
        ));
    }
    Ok(trimmed)
}

impl PersistenceService {
    /// Lists every file currently staged for a composed `Implementation` stage execution.
    pub fn list_staged_candidate_files(
        &self,
        execution_id: &str,
    ) -> Result<Vec<StagedCandidateFile>, PersistenceServiceError> {
        let execution_id = validate_safe_execution_id(execution_id)?;
        let Some(data_dir) = self.database_path().parent() else {
            return Ok(Vec::new());
        };
        let root = data_dir.join("stage_candidates").join(execution_id);
        let reconstructed = root.join("reconstructed");
        if !reconstructed.exists() {
            return Ok(Vec::new());
        }

        let mut author_by_path: BTreeMap<String, String> = BTreeMap::new();
        if let Ok(raw) = std::fs::read_to_string(root.join("manifest.json"))
            && let Ok(entries) = serde_json::from_str::<Vec<serde_json::Value>>(&raw)
        {
            for entry in entries {
                if let Some(path) = entry["path"].as_str() {
                    let author = entry["author"].as_str().unwrap_or("agent").to_owned();
                    author_by_path.insert(path.to_owned(), author);
                }
            }
        }

        let mut files = Vec::new();
        collect_staged_files(&reconstructed, &reconstructed, &author_by_path, &mut files)?;
        files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(files)
    }

    /// Returns the most recent waiting `loop_exhausted` failure checkpoint for `project_id`, if any,
    /// along with its `(checkpoint_id, expected_state_version, execution_id, diagnostic)`.
    pub fn pending_loop_exhausted_checkpoint(
        &self,
        project_id: &str,
    ) -> Result<Option<(String, u64, String, String)>, PersistenceServiceError> {
        let db = self.connection()?;
        let row: Option<(String, i64, Option<String>, String)> = db
            .query_row(
                "SELECT c.id, p.state_version, f.stage_execution_id, f.diagnostic
                   FROM stage_failure_requests f
                   JOIN checkpoints c ON c.id = f.checkpoint_id
                   JOIN pulsations p ON p.id = f.pulsation_id
                  WHERE p.project_id = ?1
                    AND c.purpose = 'stage_failure'
                    AND c.status = ?2
                    AND f.decision IS NULL
                    AND (f.error_code = 'loop_exhausted'
                         OR f.failure_class IN ('retry_budget_exhausted', 'validation_failed'))
                  ORDER BY f.updated_at DESC
                  LIMIT 1",
                params![project_id, CheckpointStatus::Waiting.as_db_value()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((checkpoint_id, state_version, direct_exec_id, diagnostic)) = row else {
            return Ok(None);
        };
        let execution_id = if let Some(eid) = direct_exec_id {
            Some(eid)
        } else {
            db.query_row(
                "SELECT e.id
                   FROM stage_executions e
                   JOIN stage_failure_requests f ON f.pulsation_id = e.pulsation_id
                  WHERE f.checkpoint_id = ?1
                  ORDER BY e.updated_at DESC
                  LIMIT 1",
                params![checkpoint_id],
                |row| row.get(0),
            )
            .optional()?
        };
        let Some(execution_id) = execution_id else {
            return Ok(None);
        };
        Ok(Some((
            checkpoint_id,
            u64::try_from(state_version).unwrap_or(1),
            execution_id,
            diagnostic,
        )))
    }

    /// Applies human edits to a staged `Implementation` candidate, re-runs deterministic host
    /// validation checks (frozen execution context first, falling back to project validation
    /// profiles) with **zero LLM/model calls**, and approves + publishes into the workspace ONLY
    /// when every required deterministic check passes (`F28-Q58`).
    pub async fn edit_and_approve_staged_candidate(
        &self,
        request: EditAndApproveStagedCandidateRequest,
    ) -> Result<EditAndApproveStagedCandidateOutcome, PersistenceServiceError> {
        let checkpoint_id = request.checkpoint_id.trim().to_owned();
        if checkpoint_id.is_empty() {
            return Err(PersistenceServiceError::Validation(
                "checkpointId cannot be empty.".into(),
            ));
        }
        let command_id = request.command_id.trim().to_owned();
        if command_id.is_empty() {
            return Err(PersistenceServiceError::Validation(
                "commandId cannot be empty.".into(),
            ));
        }
        if request.edits.is_empty() {
            return Err(PersistenceServiceError::Validation(
                "Provide at least one edited staged file before approving.".into(),
            ));
        }

        // Validate every path upfront before touching disk or SQLite.
        let mut validated_edits: Vec<(RelPath, String)> = Vec::with_capacity(request.edits.len());
        for edit in &request.edits {
            let rel =
                RelPath::new(edit.relative_path.clone()).map_err(|e| composition_invalid(&e))?;
            validated_edits.push((rel, edit.content.clone()));
        }

        // 1. Verify waiting checkpoint, command idempotency, project workspace, execution id,
        //    and load validation checks (frozen context first, then project profiles).
        struct CheckEntry {
            snapshot_id: comp::Uuid,
            snapshot: ValidationProfileSnapshot,
            required: bool,
        }
        let (pulsation_id, project_id, workspace_path, execution_id, stage_raw, checks) = {
            let db = self.connection()?;
            let waiting =
                Self::waiting_stage_failure(&db, &checkpoint_id, request.expected_state_version)?;
            // Reject duplicate command_id replays on already-resolved checkpoints (`N157`).
            let already_used: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM stage_failure_requests WHERE checkpoint_id=?1 AND justification LIKE ?2)",
                    params![checkpoint_id, format!("%commandId={command_id}%")],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if already_used {
                return Err(PersistenceServiceError::Validation(
                    "This edit-and-approve command was already processed.".into(),
                ));
            }
            let (project_id, workspace_path): (String, String) = db.query_row(
                "SELECT p.project_id, pr.workspace_path
                   FROM pulsations p
                   JOIN projects pr ON pr.id = p.project_id
                  WHERE p.id = ?1",
                params![waiting.pulsation_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let execution_id: String = if let Some(eid) = waiting.stage_execution_id {
                eid
            } else {
                db.query_row(
                    "SELECT id FROM stage_executions
                      WHERE pulsation_id = ?1
                      ORDER BY updated_at DESC
                      LIMIT 1",
                    params![waiting.pulsation_id],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or_else(|| {
                    PersistenceServiceError::NotFound(
                        "No staged Implementation execution found for this checkpoint.".into(),
                    )
                })?
            };
            let _ = validate_safe_execution_id(&execution_id)?;

            // Prefer frozen execution validation context (`host_coordinator.rs:1539`) so Cargo
            // presets and pinned executables are always honored; fall back to project profiles.
            let mut checks: Vec<CheckEntry> = Vec::new();
            if let Some((_, frozen)) = Self::frozen_validation_context(&db, &execution_id)? {
                for entry in frozen {
                    checks.push(CheckEntry {
                        snapshot_id: entry.snapshot_id,
                        snapshot: entry.snapshot,
                        required: true,
                    });
                }
            } else {
                let mut stmt = db.prepare(
                    "SELECT profile_json FROM project_validation_profiles
                      WHERE project_id = ?1
                      ORDER BY check_ref ASC",
                )?;
                let rows = stmt.query_map(params![project_id], |row| row.get::<_, String>(0))?;
                for raw in rows {
                    let raw = raw?;
                    let profile: comp::ValidationCommandProfileV1 = serde_json::from_str(&raw)
                        .map_err(|e| {
                            PersistenceServiceError::Runtime(format!(
                                "Corrupt project_validation_profiles JSON: {e}"
                            ))
                        })?;
                    let origin = if profile.toolchain_identity == "cargo" {
                        ProfileOrigin::Preset
                    } else {
                        ProfileOrigin::Custom
                    };
                    let snapshot =
                        resolve_profile(&profile, origin).map_err(|e| composition_invalid(&e))?;
                    let snapshot_id =
                        comp::Uuid::new(uuid::Uuid::new_v4().to_string()).expect("valid uuid");
                    checks.push(CheckEntry {
                        snapshot_id,
                        snapshot,
                        required: profile.required,
                    });
                }
            }
            (
                waiting.pulsation_id,
                project_id,
                workspace_path,
                execution_id,
                waiting.stage_raw,
                checks,
            )
        };

        let Some(data_dir) = self.database_path().parent() else {
            return Err(PersistenceServiceError::Runtime(
                "Database directory unavailable for staged candidate edits.".into(),
            ));
        };
        let root = data_dir.join("stage_candidates").join(&execution_id);
        let reconstructed = root.join("reconstructed");
        if !reconstructed.exists() {
            return Err(PersistenceServiceError::NotFound(
                "No staged candidate files exist for this execution.".into(),
            ));
        }

        // 2. Write ONLY actually-modified human edits into the staged candidate directory and
        //    update `manifest.json` (`"author": "developer"`). NEVER touch `write_history` or
        //    the live repository checkout until all required deterministic checks pass!
        let mut manifest: Vec<serde_json::Value> =
            std::fs::read_to_string(root.join("manifest.json"))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
        let mut edited_paths = Vec::with_capacity(validated_edits.len());

        for (rel, content) in &validated_edits {
            let target =
                reconstructed.join(rel.as_str().replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let existing = std::fs::read(&target).ok();
            let after_bytes = content.as_bytes();
            if existing.as_deref() == Some(after_bytes) {
                continue;
            }
            let after_hash = Sha256Hex::of(after_bytes).as_str().to_owned();
            std::fs::write(&target, after_bytes)?;

            manifest.retain(|entry| entry["path"].as_str() != Some(rel.as_str()));
            manifest.push(serde_json::json!({
                "path": rel.as_str(),
                "sha256": after_hash,
                "author": "developer",
                "commandId": command_id,
            }));
            edited_paths.push(rel.as_str().to_owned());
        }
        manifest.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        std::fs::write(
            root.join("manifest.json"),
            serde_json::to_string_pretty(&manifest)
                .map_err(|e| PersistenceServiceError::Runtime(e.to_string()))?,
        )?;

        // 3. Materialize the full staged candidate and run deterministic host checks with
        //    ZERO LLM/model calls.
        let staged_files = self.list_staged_candidate_files(&execution_id)?;
        let mut staged: Vec<(RelPath, String)> = Vec::with_capacity(staged_files.len());
        for file in &staged_files {
            let rel =
                RelPath::new(file.relative_path.clone()).map_err(|e| composition_invalid(&e))?;
            staged.push((rel, file.content.clone()));
        }
        let check_dir = root.join("human-check");
        let workspace_root = Path::new(&workspace_path);
        let candidate = materialize_candidate(workspace_root, &staged, &check_dir)
            .map_err(|e| composition_invalid(&e))?;

        let cancellation = CancellationToken::new();
        let resolver = |_: &str| -> Option<comp::Handle> { None };
        let stage_exec_uuid = comp::Uuid::new(execution_id.clone())
            .unwrap_or_else(|_| comp::Uuid::new(uuid::Uuid::new_v4().to_string()).expect("uuid"));
        let mut receipts: Vec<ValidationReceiptV1> = Vec::with_capacity(checks.len());
        let mut findings: Vec<String> = Vec::new();

        for check in &checks {
            let ctx = ReceiptContext {
                stage_execution_id: stage_exec_uuid.clone(),
                parent_generation: 0,
                profile_snapshot_id: check.snapshot_id.clone(),
                extra_environment: Vec::new(),
            };
            let receipt =
                run_check(&check.snapshot, &candidate, &ctx, &resolver, &cancellation).await;
            if check.required && receipt.status != comp::ReceiptStatus::Passed {
                let first_msg = receipt
                    .diagnostics
                    .first()
                    .map(|d| d.message.clone())
                    .or_else(|| {
                        (!receipt.stderr.text.trim().is_empty())
                            .then(|| receipt.stderr.text.clone())
                    })
                    .or_else(|| {
                        (!receipt.stdout.text.trim().is_empty())
                            .then(|| receipt.stdout.text.clone())
                    })
                    .unwrap_or_else(|| {
                        format!("Check `{}` did not pass.", check.snapshot.profile.check_ref)
                    });
                findings.push(format!("{}: {first_msg}", check.snapshot.profile.check_ref));
            }
            receipts.push(receipt);
        }

        if !findings.is_empty() {
            return Ok(EditAndApproveStagedCandidateOutcome::ChecksFailed {
                checkpoint_id,
                execution_id,
                edited_paths,
                findings,
                receipts,
                zero_model_calls: true,
            });
        }

        // 4. All required deterministic host checks passed:
        //    a) Publish staged files into the live workspace checkout.
        //    b) Record durable `write_history` rows with `author_kind = 'developer'` (matching
        //       `mediated_writes/history.rs:58` so `write_history()` & `preview_undo()` parse cleanly).
        //    c) Mark `stage_executions.status = 'accepted'` with incremented `execution_version`,
        //       approve checkpoint, and complete the pulsation cleanly (never stranding in `running`).
        struct PublishedWriteRow {
            path: String,
            before_blob: Option<Vec<u8>>,
            before_hash: Option<String>,
            after_blob: Vec<u8>,
            after_hash: String,
        }
        let mut published_rows: Vec<PublishedWriteRow> = Vec::with_capacity(staged_files.len());
        for file in &staged_files {
            let rel_os = file
                .relative_path
                .replace('/', std::path::MAIN_SEPARATOR_STR);
            let live_target = workspace_root.join(&rel_os);
            if let Some(parent) = live_target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let before_blob = std::fs::read(&live_target).ok();
            let before_hash = before_blob
                .as_ref()
                .map(|b| Sha256Hex::of(b).as_str().to_owned());
            let after_blob = file.content.as_bytes().to_vec();
            let after_hash = Sha256Hex::of(&after_blob).as_str().to_owned();
            std::fs::write(&live_target, &after_blob)?;
            published_rows.push(PublishedWriteRow {
                path: file.relative_path.clone(),
                before_blob,
                before_hash,
                after_blob,
                after_hash,
            });
        }

        {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let waiting =
                Self::waiting_stage_failure(&tx, &checkpoint_id, request.expected_state_version)?;
            let current = Self::find_pulsation_by_id(&tx, &waiting.pulsation_id)?
                .ok_or_else(|| PersistenceServiceError::NotFound("Pulsation not found.".into()))?;
            let stage = PulsationStage::from_db_value(&stage_raw).ok_or_else(|| {
                PersistenceServiceError::Runtime("Invalid stage on failure checkpoint.".into())
            })?;
            let now = Self::now_iso();
            for row in &published_rows {
                tx.execute(
                    "INSERT INTO write_history(
                         project, execution, author_kind, agent_id, agent_name, agent_version,
                         path, before_blob, before_hash, after_blob, after_hash, state, written_at
                     ) VALUES (?1, ?2, 'developer', NULL, NULL, NULL, ?3, ?4, ?5, ?6, ?7, 'applied', ?8)",
                    params![
                        project_id,
                        execution_id,
                        row.path,
                        row.before_blob,
                        row.before_hash,
                        row.after_blob,
                        row.after_hash,
                        now,
                    ],
                )?;
            }
            tx.execute(
                "UPDATE checkpoints SET status=?2, updated_at=?3 WHERE id=?1",
                params![checkpoint_id, CheckpointStatus::Approved.as_db_value(), now],
            )?;
            tx.execute(
                "UPDATE stage_failure_requests
                    SET decision='continue_anyway',
                        justification=?2,
                        resolved_at=?3,
                        updated_at=?3
                  WHERE checkpoint_id=?1",
                params![
                    checkpoint_id,
                    format!(
                        "Edit and approve (commandId={command_id}; developer-authored staged candidate; {} file(s); {} deterministic check(s) passed; 0 model calls)",
                        edited_paths.len(),
                        receipts.len()
                    ),
                    now,
                ],
            )?;
            tx.execute(
                "UPDATE stage_executions
                    SET status='accepted',
                        execution_version = execution_version + 1,
                        updated_at=?2
                  WHERE id=?1",
                params![execution_id, now],
            )?;
            let _ = Self::transition_pulsation(
                &tx,
                &current,
                PulsationStatus::Done,
                stage,
                "implementation_edit_and_approve",
                Some(&format!(
                    "Developer-edited staged candidate passed {} deterministic host check(s) with 0 model calls and was published to workspace.",
                    receipts.len()
                )),
            )?;
            tx.commit()?;
        }

        Ok(EditAndApproveStagedCandidateOutcome::Approved {
            checkpoint_id,
            pulsation_id,
            execution_id,
            edited_paths,
            receipts,
            zero_model_calls: true,
        })
    }
}

fn collect_staged_files(
    root: &Path,
    dir: &Path,
    authors: &BTreeMap<String, String>,
    out: &mut Vec<StagedCandidateFile>,
) -> Result<(), PersistenceServiceError> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            collect_staged_files(root, &path, authors, out)?;
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| PersistenceServiceError::Runtime(e.to_string()))?
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = std::fs::read(&path)?;
            let sha256 = Sha256Hex::of(&bytes).as_str().to_owned();
            let content = String::from_utf8_lossy(&bytes).into_owned();
            let author_kind = authors
                .get(&rel)
                .cloned()
                .unwrap_or_else(|| "agent".to_owned());
            out.push(StagedCandidateFile {
                relative_path: rel,
                content,
                sha256,
                author_kind,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::SchemaV1;
    use crate::persistence_service::{CreateProjectRequest, CreatePulsationRequest};
    use comp::{CheckKind, Handle, Uuid as CompUuid, ValidationCommandProfileV1};

    fn test_service(dir: &Path) -> PersistenceService {
        PersistenceService::initialize(dir).expect("init test persistence")
    }

    #[tokio::test]
    async fn f28_q58_edit_and_approve_refuses_failing_checks_keeps_history_clean_then_publishes_with_developer_author()
     {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().join("data");
        let workspace = tmp.path().join("workspace");
        std::fs::create_dir_all(&data_dir).expect("mkdir data");
        std::fs::create_dir_all(workspace.join("src")).expect("mkdir src");
        std::fs::write(
            workspace.join("src/lib.rs"),
            "pub fn broken() -> bool { false }\n",
        )
        .expect("seed file");

        let service = test_service(&data_dir);
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.to_string_lossy().into_owned(),
                name: Some("q58-demo".into()),
            })
            .expect("create project")
            .project;

        // Register a deterministic host validation check (direct native executable, zero model calls).
        #[cfg(windows)]
        let (executable, args) = (
            "C:\\Windows\\System32\\findstr.exe".to_string(),
            vec!["/C:FIXED_BY_HUMAN".to_string(), "src\\lib.rs".to_string()],
        );
        #[cfg(not(windows))]
        let (executable, args) = (
            if Path::new("/usr/bin/grep").exists() {
                "/usr/bin/grep".to_string()
            } else {
                "/bin/grep".to_string()
            },
            vec![
                "-q".to_string(),
                "FIXED_BY_HUMAN".to_string(),
                "src/lib.rs".to_string(),
            ],
        );

        let profile = ValidationCommandProfileV1 {
            schema_version: SchemaV1,
            profile_id: CompUuid::new(uuid::Uuid::new_v4().to_string()).expect("uuid"),
            profile_version: 1,
            check_ref: Handle::new("check_fixed").expect("handle"),
            kind: CheckKind::Custom,
            required: true,
            executable,
            argv: args,
            cwd_relative_path: ".".into(),
            input_globs: vec!["src/**".into()],
            environment_names: Vec::new(),
            toolchain_identity: "custom-check".into(),
            timeout_seconds: 30,
            max_log_bytes: 65_536,
        };
        let profile_json = serde_json::to_string(&profile).expect("serialize profile");

        let pulsation = service
            .create_pulsation(CreatePulsationRequest {
                project_id: project.id.clone(),
                feature_name: "F28-Q58 test".into(),
            })
            .expect("create pulsation")
            .pulsation;

        let execution_id = uuid::Uuid::new_v4().to_string();
        let checkpoint_id = uuid::Uuid::new_v4().to_string();
        let job_id = uuid::Uuid::new_v4().to_string();
        let budget_id = uuid::Uuid::new_v4().to_string();
        let policy_id = uuid::Uuid::new_v4().to_string();
        let now = PersistenceService::now_iso();

        {
            let db = service.connection().expect("db");
            let stage_db = PulsationStage::Code.as_db_value();
            db.execute(
                "INSERT INTO project_validation_profiles(project_id, check_ref, profile_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![project.id, "check_fixed", profile_json, now],
            )
            .expect("insert validation profile");
            db.execute(
                "INSERT INTO jobs(
                     id, pulsation_id, kind, status, created_at, updated_at,
                     project_id, input_revision, generation, state_version, idempotency_key
                 ) VALUES (?1, ?2, 'run_stage::Code', 'interrupted', ?3, ?3, ?4, 1, 1, 2, ?1)",
                params![job_id, pulsation.id, now, project.id],
            )
            .expect("insert job");
            db.execute(
                "INSERT INTO stage_budget_accounts(
                     id, pulsation_id, stage, logical_stage_key, policy_sha256,
                     initial_invocation_limit, extra_invocation_limit,
                     initial_output_token_limit, extra_output_token_limit,
                     initial_prompt_char_limit, extra_prompt_char_limit,
                     created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, '0000000000000000000000000000000000000000000000000000000000000000',
                           4, 1, 10000, 1000, 100000, 10000, ?5, ?5)",
                params![
                    budget_id,
                    pulsation.id,
                    stage_db,
                    format!("{}:{stage_db}", pulsation.id),
                    now
                ],
            )
            .expect("insert budget");
            db.execute(
                "INSERT INTO composition_policy_snapshots(id, kind, project_id, sha256, snapshot_json, created_at)
                 VALUES (?1, 'validation_profile', ?2, '0000000000000000000000000000000000000000000000000000000000000000', '{}', ?3)",
                params![policy_id, project.id, now],
            )
            .expect("insert policy snapshot");
            db.execute(
                "INSERT INTO stage_executions(
                     id, pulsation_id, job_id, parent_generation, parent_input_revision,
                     parent_state_version, stage, budget_account_id, recipe_version,
                     policy_snapshot_id, plan_json, plan_sha256, status, execution_version,
                     created_at, updated_at
                 ) VALUES (?1, ?2, ?3, 1, 1, 2, ?4, ?5, 1, ?6, '{}', '0000000000000000000000000000000000000000000000000000000000000000', 'parked', 1, ?7, ?7)",
                params![execution_id, pulsation.id, job_id, stage_db, budget_id, policy_id, now],
            )
            .expect("insert stage_execution");
            db.execute(
                "UPDATE pulsations SET status='checkpoint', stage=?2, state_version=2, input_revision=1 WHERE id=?1",
                params![pulsation.id, stage_db],
            )
            .expect("update pulsation");
            db.execute(
                "INSERT INTO checkpoints(
                     id, pulsation_id, stage, status, created_at, updated_at,
                     kind, input_revision, state_version, producer_job_id, generation, purpose
                 ) VALUES (?1, ?2, ?3, 'waiting', ?4, ?4, 'stage_failure', 1, 2, ?5, 1, 'stage_failure')",
                params![checkpoint_id, pulsation.id, stage_db, now, job_id],
            )
            .expect("insert checkpoint");
            db.execute(
                "INSERT INTO stage_failure_requests(
                     checkpoint_id, pulsation_id, job_id, stage, failure_class,
                     allow_retry, allow_revision, error_code, diagnostic,
                     stage_execution_id, allow_continue_anyway, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, 'retry_budget_exhausted', 1, 0, 'loop_exhausted', 'Agent exhausted 3/3 return rounds', ?5, 1, ?6, ?6)",
                params![checkpoint_id, pulsation.id, job_id, stage_db, execution_id, now],
            )
            .expect("insert stage_failure_request");
        }

        // Stage candidate files outside workspace.
        let staged_root = data_dir.join("stage_candidates").join(&execution_id);
        let staged_file = staged_root.join("reconstructed").join("src").join("lib.rs");
        std::fs::create_dir_all(staged_file.parent().expect("parent")).expect("mkdir staged");
        std::fs::write(&staged_file, "pub fn still_broken() -> bool { false }\n")
            .expect("write staged");
        std::fs::write(
            staged_root.join("manifest.json"),
            r#"[{"path":"src/lib.rs","sha256":"abc","author":"agent"}]"#,
        )
        .expect("write manifest");

        // Path traversal guard rejects bad execution IDs.
        assert!(service.list_staged_candidate_files("../escape").is_err());

        // Pending loop-exhausted checkpoint lookup finds it.
        let pending = service
            .pending_loop_exhausted_checkpoint(&project.id)
            .expect("lookup")
            .expect("should find waiting loop_exhausted checkpoint");
        assert_eq!(pending.0, checkpoint_id);
        assert_eq!(pending.1, 2);
        assert_eq!(pending.2, execution_id);

        // Attempt 1: Human edit still fails deterministic host check -> MUST refuse approval,
        // keep staged edit intact, and leave `write_history` + live workspace 100% clean!
        let fail_outcome = service
            .edit_and_approve_staged_candidate(EditAndApproveStagedCandidateRequest {
                checkpoint_id: checkpoint_id.clone(),
                expected_state_version: 2,
                command_id: "cmd-edit-fail".into(),
                edits: vec![StagedFileEdit {
                    relative_path: "src/lib.rs".into(),
                    content: "pub fn partial_attempt() -> bool { false }\n".into(),
                }],
            })
            .await
            .expect("run failing check");
        match fail_outcome {
            EditAndApproveStagedCandidateOutcome::ChecksFailed {
                findings,
                zero_model_calls,
                ..
            } => {
                assert!(zero_model_calls);
                assert!(!findings.is_empty());
            }
            other => panic!("expected ChecksFailed, got {other:?}"),
        }
        assert!(
            std::fs::read_to_string(&staged_file)
                .expect("read staged")
                .contains("partial_attempt")
        );
        assert!(
            std::fs::read_to_string(workspace.join("src/lib.rs"))
                .expect("read live")
                .contains("broken"),
            "live workspace must stay untouched when checks fail"
        );
        assert!(
            service
                .write_history(&project.id, &execution_id)
                .expect("write_history must parse cleanly")
                .is_empty(),
            "write_history must stay empty until checks pass"
        );

        // Attempt 2: Human fixes the file so deterministic host check passes -> approves & publishes!
        let ok_outcome = service
            .edit_and_approve_staged_candidate(EditAndApproveStagedCandidateRequest {
                checkpoint_id: checkpoint_id.clone(),
                expected_state_version: 2,
                command_id: "cmd-edit-pass".into(),
                edits: vec![StagedFileEdit {
                    relative_path: "src/lib.rs".into(),
                    content: "pub fn fixed() -> bool { true } // FIXED_BY_HUMAN\n".into(),
                }],
            })
            .await
            .expect("run passing check");
        match ok_outcome {
            EditAndApproveStagedCandidateOutcome::Approved {
                zero_model_calls,
                receipts,
                ..
            } => {
                assert!(zero_model_calls);
                assert_eq!(receipts.len(), 1);
                assert_eq!(receipts[0].status, comp::ReceiptStatus::Passed);
            }
            other => panic!("expected Approved, got {other:?}"),
        }

        // Verify live workspace received the approved file, `write_history()` parses cleanly as
        // `Author::Developer` (zero NULL panic!), stage_execution is `accepted` (version 2),
        // and pulsation transitioned cleanly to `Done` (never stranded in `Running`).
        assert!(
            std::fs::read_to_string(workspace.join("src/lib.rs"))
                .expect("read published live file")
                .contains("FIXED_BY_HUMAN")
        );
        let history = service
            .write_history(&project.id, &execution_id)
            .expect("write_history must parse Author::Developer cleanly");
        assert_eq!(history.len(), 1);
        assert_eq!(
            history[0].writer.author,
            crate::mediated_writes::Author::Developer
        );
        let (exec_status, exec_ver, pulse_status): (String, i64, String) = {
            let db = service.connection().expect("db");
            let (s, v): (String, i64) = db
                .query_row(
                    "SELECT status, execution_version FROM stage_executions WHERE id=?1",
                    params![execution_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .expect("stage_execution");
            let ps: String = db
                .query_row(
                    "SELECT status FROM pulsations WHERE id=?1",
                    params![pulsation.id],
                    |r| r.get(0),
                )
                .expect("pulsation");
            (s, v, ps)
        };
        assert_eq!(exec_status, "accepted");
        assert_eq!(exec_ver, 2);
        assert_eq!(pulse_status, "done");
    }
}
