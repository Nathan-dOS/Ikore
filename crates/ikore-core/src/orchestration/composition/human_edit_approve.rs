//! Feature 28 `F28-Q58`: the developer's *"Edit and approve"* in the default `Implementation`
//! pipeline, offered when a composed stage pauses because its candidate fails a host check.
//!
//! The candidate lives in `<data_dir>/stage_candidates/<execution_id>/reconstructed/`, outside
//! the workspace, until the stage is accepted exactly once (SC-018). An edit never publishes
//! anything by itself. It is kept as a *developer revision* bound to the checkpoint decision, and
//! the paused stage resumes on the ordinary path:
//!
//! 1. the validated units are reused, so no model runs again (SC-016);
//! 2. the developer's text replaces the agent's in every reconstructed file it covers;
//! 3. the host runs its own checks on that candidate, with no automatic return round;
//! 4. a pass is accepted and published like any other stage, and the pipeline goes on;
//! 5. a failure pauses the stage again with the edit still in the candidate.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use super::composition_persistence::composition_invalid;
use super::{
    CheckpointStatus, PersistenceService, PersistenceServiceError, Pulsation, PulsationStage,
    StageFailureDecision, mandate_persistence,
};
use crate::orchestration::composition::{RelPath, Sha256Hex};
use crate::sky_host::agent_session::SkyStageTransition;

/// Prefix of the decision note that binds a developer revision to its checkpoint.
const REVISION_MARKER: &str = "developer_edit:";
/// The acceptance limit of a stage artifact, checked before the decision is spent.
const MAX_EDITED_FILE_BYTES: usize = 1024 * 1024;
const AUTHOR_AGENT: &str = "agent";
const AUTHOR_DEVELOPER: &str = "developer";
/// Where the texts of the agent stay once the developer changed them.
const AGENT_TEXTS: &str = "agent-text";

/// One file of a paused stage's candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedCandidateFile {
    pub relative_path: String,
    pub content: String,
    pub sha256: String,
    /// `"agent"`, or `"developer"` once an edit covered the file.
    pub author_kind: String,
}

/// A paused stage whose candidate the developer may edit and approve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditableCandidate {
    pub checkpoint_id: String,
    pub expected_state_version: u64,
    pub pulsation_id: String,
    pub execution_id: String,
    pub stage: PulsationStage,
    /// `loop_exhausted` after the automatic return rounds, `validation_failed` otherwise.
    pub error_code: String,
    pub diagnostic: String,
    /// Whether "One more round" is still offered next to the edit.
    pub allow_retry: bool,
}

/// The new text of one candidate file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedFileEdit {
    pub relative_path: String,
    pub content: String,
}

/// "Edit and approve" of the candidate behind one waiting checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditAndApproveStagedCandidateRequest {
    pub checkpoint_id: String,
    pub expected_state_version: u64,
    pub edits: Vec<StagedFileEdit>,
}

/// The decision was taken: the stage is queued for the host checks on the edited candidate.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditAndApproveStagedCandidateResponse {
    pub pulsation: Pulsation,
    pub execution_id: String,
    pub edited_paths: Vec<String>,
}

/// The developer's text per relative path, as the resumed stage reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeveloperRevisionV1 {
    schema_version: u8,
    files: BTreeMap<String, String>,
}

fn invalid(message: impl Into<String>) -> PersistenceServiceError {
    PersistenceServiceError::Validation(message.into())
}

fn runtime(error: impl std::fmt::Display) -> PersistenceServiceError {
    PersistenceServiceError::Runtime(error.to_string())
}

/// An execution id names one directory below `stage_candidates`, never a path.
fn safe_execution_id(raw: &str) -> Result<&str, PersistenceServiceError> {
    uuid::Uuid::parse_str(raw)
        .map(|_| raw)
        .map_err(|_| invalid("Invalid stage execution id."))
}

fn native(relative: &str) -> String {
    relative.replace('/', std::path::MAIN_SEPARATOR_STR)
}

fn read_manifest(root: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(root.join("manifest.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

impl PersistenceService {
    fn stage_candidate_root(&self, execution_id: &str) -> Result<PathBuf, PersistenceServiceError> {
        let execution_id = safe_execution_id(execution_id)?;
        let data_dir = self
            .database_path()
            .parent()
            .ok_or_else(|| runtime("Data directory unavailable for the stage candidate."))?;
        Ok(data_dir.join("stage_candidates").join(execution_id))
    }

    /// The paused stages of a project whose candidate the developer can edit, newest first. Every
    /// unit must be validated: a stage that stopped before that has nothing to approve.
    pub fn editable_candidates(
        &self,
        project_id: &str,
    ) -> Result<Vec<EditableCandidate>, PersistenceServiceError> {
        let db = self.connection()?;
        let mut statement = db.prepare(
            "SELECT c.id,p.state_version,p.id,f.stage_execution_id,f.stage,f.error_code,f.diagnostic,f.allow_retry
               FROM stage_failure_requests f
               JOIN checkpoints c ON c.id=f.checkpoint_id
               JOIN pulsations p ON p.id=f.pulsation_id
              WHERE p.project_id=?1 AND p.status='checkpoint' AND c.status='waiting'
                AND c.purpose='stage_failure' AND c.state_version=p.state_version
                AND f.decision IS NULL AND f.failure_class='validation_failed'
                AND f.stage IN (?2,?3) AND f.stage_execution_id IS NOT NULL
                AND EXISTS(SELECT 1 FROM stage_work_units u WHERE u.execution_id=f.stage_execution_id)
                AND NOT EXISTS(SELECT 1 FROM stage_work_units u
                                WHERE u.execution_id=f.stage_execution_id AND u.state<>'validated')
              ORDER BY f.created_at DESC,f.rowid DESC",
        )?;
        let rows = statement
            .query_map(
                params![
                    project_id,
                    PulsationStage::Code.as_db_value(),
                    PulsationStage::Test.as_db_value()
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(4)?,
                        EditableCandidate {
                            checkpoint_id: row.get(0)?,
                            expected_state_version: row.get(1)?,
                            pulsation_id: row.get(2)?,
                            execution_id: row.get(3)?,
                            stage: PulsationStage::Code,
                            error_code: row.get(5)?,
                            diagnostic: row.get(6)?,
                            allow_retry: row.get(7)?,
                        },
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(stage, candidate)| {
                Ok(EditableCandidate {
                    stage: PulsationStage::from_db_value(&stage)
                        .ok_or_else(|| runtime("Invalid stage in the failure checkpoint."))?,
                    ..candidate
                })
            })
            .collect()
    }

    /// Every file of a composed stage's candidate, ordered by path.
    pub fn list_staged_candidate_files(
        &self,
        execution_id: &str,
    ) -> Result<Vec<StagedCandidateFile>, PersistenceServiceError> {
        let root = self.stage_candidate_root(execution_id)?;
        let mut files = Vec::new();
        for entry in read_manifest(&root) {
            let Some(path) = entry["path"].as_str() else {
                continue;
            };
            let relative = RelPath::new(path.to_owned()).map_err(|e| composition_invalid(&e))?;
            let bytes = std::fs::read(root.join("reconstructed").join(native(relative.as_str())))?;
            files.push(StagedCandidateFile {
                sha256: Sha256Hex::of(&bytes).as_str().to_owned(),
                content: String::from_utf8(bytes)
                    .map_err(|_| invalid(format!("`{relative}` is not a text file.")))?,
                relative_path: relative.as_str().to_owned(),
                author_kind: entry["author"].as_str().unwrap_or(AUTHOR_AGENT).to_owned(),
            });
        }
        files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(files)
    }

    /// Mirrors the candidate the host is about to check into the inspection copy the developer
    /// reads: units reused from an earlier generation and developer revisions reach it here.
    pub(super) fn mirror_staged_outputs(
        &self,
        execution_id: &str,
        staged: &[(RelPath, String)],
        developer_edits: &BTreeMap<String, String>,
    ) -> Result<(), PersistenceServiceError> {
        let root = self.stage_candidate_root(execution_id)?;
        let mut manifest = read_manifest(&root);
        for (path, content) in staged {
            let author = if developer_edits.contains_key(&path.canonical_key()) {
                AUTHOR_DEVELOPER
            } else {
                AUTHOR_AGENT
            };
            let target = root.join("reconstructed").join(native(path.as_str()));
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            // The agent's own text is kept beside the developer's: it tells their lines apart
            // in the diff (`N122`).
            let was_agents = manifest.iter().any(|entry| {
                entry["path"].as_str() == Some(path.as_str())
                    && entry["author"].as_str().unwrap_or(AUTHOR_AGENT) == AUTHOR_AGENT
            });
            if author == AUTHOR_DEVELOPER && was_agents && target.is_file() {
                let kept = root.join(AGENT_TEXTS).join(native(path.as_str()));
                if let Some(parent) = kept.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::copy(&target, &kept)?;
            }
            std::fs::write(&target, content)?;
            let producer = manifest
                .iter()
                .find(|entry| entry["path"].as_str() == Some(path.as_str()))
                .map(|entry| entry["producerUnit"].clone())
                .unwrap_or_default();
            manifest.retain(|entry| entry["path"].as_str() != Some(path.as_str()));
            manifest.push(serde_json::json!({
                "path": path.as_str(),
                "sha256": Sha256Hex::of(content.as_bytes()),
                "producerUnit": producer,
                "author": author,
            }));
        }
        manifest.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        std::fs::create_dir_all(&root)?;
        std::fs::write(
            root.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).map_err(runtime)?,
        )?;
        Ok(())
    }

    /// Who wrote each line of a file a stage published: the agent of the stage, except the lines
    /// the developer changed in "Edit and approve" (`N122`, `I42`). `None` when the change is too
    /// large to tell.
    pub fn publication_authors(
        &self,
        artifact_id: &str,
        relative_path: &str,
        before: &str,
        after: &str,
    ) -> Result<Option<Vec<crate::mediated_writes::Author>>, PersistenceServiceError> {
        use crate::mediated_writes::Author;
        use ikore_contracts::line_diff::line_authors;
        let row: Option<(Option<String>, Option<String>)> = self
            .connection()?
            .query_row(
                "SELECT j.kind, (SELECT e.id FROM stage_executions e WHERE e.job_id=j.id
                                        ORDER BY e.rowid DESC LIMIT 1)
                   FROM artifacts a JOIN jobs j ON j.id=a.producer_job_id WHERE a.id=?1",
                [artifact_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (kind, execution) = row.unwrap_or_default();
        let stage = kind
            .as_deref()
            .and_then(|kind| kind.rsplit("::").next())
            .unwrap_or("agent");
        let agent = Author::Agent {
            name: stage.to_owned(),
            id: stage.to_ascii_lowercase(),
            version: String::new(),
        };
        let untouched = vec![Author::Before; before.split_inclusive('\n').count()];
        let kept = match execution {
            Some(execution) => {
                let path =
                    RelPath::new(relative_path.to_owned()).map_err(|e| composition_invalid(&e))?;
                std::fs::read_to_string(
                    self.stage_candidate_root(&execution)?
                        .join(AGENT_TEXTS)
                        .join(native(path.as_str())),
                )
                .ok()
            }
            None => None,
        };
        Ok(match kept {
            Some(text) => line_authors(before, &text, &untouched, agent)
                .and_then(|authors| line_authors(&text, after, &authors, Author::Developer)),
            None => line_authors(before, after, &untouched, agent),
        })
    }

    /// Keeps the text of an edit that cannot be used any more as plain files the developer can
    /// open, and says where.
    pub(super) fn keep_unused_edit(
        &self,
        execution_id: &str,
        edits: &BTreeMap<String, String>,
    ) -> Result<PathBuf, PersistenceServiceError> {
        let folder = self
            .stage_candidate_root(execution_id)?
            .join("your-version");
        for (path, content) in edits {
            let path = RelPath::new(path.clone()).map_err(|e| composition_invalid(&e))?;
            let target = folder.join(native(path.as_str()));
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, content)?;
        }
        Ok(folder)
    }

    /// Approves the candidate of a paused stage with the developer's edits (`F28-Q58`). The
    /// stage goes back to the queue and the host checks decide: nothing is published here and no
    /// model is called.
    pub fn edit_and_approve_staged_candidate(
        &self,
        request: EditAndApproveStagedCandidateRequest,
    ) -> Result<EditAndApproveStagedCandidateResponse, PersistenceServiceError> {
        let checkpoint_id = request.checkpoint_id.trim();
        let mut seen = HashSet::new();
        let mut edits = Vec::with_capacity(request.edits.len());
        for edit in &request.edits {
            let path =
                RelPath::new(edit.relative_path.clone()).map_err(|e| composition_invalid(&e))?;
            if !seen.insert(path.canonical_key()) {
                return Err(invalid(format!("`{path}` was sent twice.")));
            }
            if edit.content.len() > MAX_EDITED_FILE_BYTES || edit.content.contains('\0') {
                return Err(invalid(format!(
                    "`{path}` must be a text file of at most 1 MiB."
                )));
            }
            edits.push((path, edit.content.as_str()));
        }

        let (waiting, project_id, workspace) = {
            let db = self.connection()?;
            let waiting =
                Self::waiting_stage_failure(&db, checkpoint_id, request.expected_state_version)?;
            let (project_id, workspace): (String, String) = db.query_row(
                "SELECT project.id,project.workspace_path FROM pulsations p
                 JOIN projects project ON project.id=p.project_id WHERE p.id=?1",
                [&waiting.pulsation_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            (waiting, project_id, workspace)
        };
        let execution_id = self
            .editable_candidates(&project_id)?
            .into_iter()
            .find(|candidate| candidate.checkpoint_id == checkpoint_id)
            .map(|candidate| candidate.execution_id)
            .ok_or_else(|| {
                invalid("Only a candidate that failed a host check can be edited and approved.")
            })?;

        // The revision keeps the developer's earlier text of files this edit did not touch.
        let staged = self.list_staged_candidate_files(&execution_id)?;
        let mut files: BTreeMap<String, String> = staged
            .iter()
            .filter(|file| file.author_kind == AUTHOR_DEVELOPER)
            .map(|file| (file.relative_path.clone(), file.content.clone()))
            .collect();
        let mut edited_paths = Vec::new();
        for (path, content) in edits {
            let file = staged
                .iter()
                .find(|file| file.relative_path.eq_ignore_ascii_case(path.as_str()))
                .ok_or_else(|| invalid(format!("`{path}` is not part of this candidate.")))?;
            if file.content != content {
                files.insert(file.relative_path.clone(), content.to_owned());
                edited_paths.push(file.relative_path.clone());
            }
        }
        if edited_paths.is_empty() {
            return Err(invalid("Change at least one file before approving."));
        }
        let covered = files.keys().cloned().collect::<Vec<_>>();
        let revision = serde_json::to_vec_pretty(&DeveloperRevisionV1 {
            schema_version: 1,
            files,
        })
        .map_err(runtime)?;
        let marker = format!("{REVISION_MARKER}{}", Sha256Hex::of(&revision).as_str());
        let target = self.revision_path(&execution_id, checkpoint_id)?;
        // A revision becomes the stage's only once the decision names its digest.
        let draft = target.with_extension("draft");
        std::fs::write(&draft, &revision)?;
        std::fs::rename(&draft, &target)?;

        let guard = self.sky_completion_guard(&waiting.pulsation_id);
        let _hold = guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pulsation = self.commit_stage_with_sky(
            &waiting.producer_job_id,
            &project_id,
            Path::new(&workspace),
            |tx| {
                let pulsation = Self::resume_with_developer_edit_in_tx(
                    tx,
                    checkpoint_id,
                    request.expected_state_version,
                    &marker,
                    &covered,
                )?;
                Ok((pulsation, SkyStageTransition::Park))
            },
        )?;
        self.wake_scheduler();
        Ok(EditAndApproveStagedCandidateResponse {
            pulsation,
            execution_id,
            edited_paths,
        })
    }

    fn revision_path(
        &self,
        execution_id: &str,
        checkpoint_id: &str,
    ) -> Result<PathBuf, PersistenceServiceError> {
        let checkpoint_id = safe_execution_id(checkpoint_id)?;
        Ok(self
            .stage_candidate_root(execution_id)?
            .join(format!("developer-revision-{checkpoint_id}.json")))
    }

    fn resume_with_developer_edit_in_tx(
        tx: &Transaction<'_>,
        checkpoint_id: &str,
        expected_state_version: u64,
        marker: &str,
        covered: &[String],
    ) -> Result<Pulsation, PersistenceServiceError> {
        let waiting = Self::waiting_stage_failure(tx, checkpoint_id, expected_state_version)?;
        let stage = PulsationStage::from_db_value(&waiting.stage_raw)
            .ok_or_else(|| runtime("Invalid stage in the failure checkpoint."))?;
        let current = Self::find_pulsation_by_id(tx, &waiting.pulsation_id)?.ok_or_else(|| {
            PersistenceServiceError::NotFound("The failure's pulsation was not found.".into())
        })?;
        let decision = StageFailureDecision::RetryStage.as_db_value();
        let now = Self::now_iso();
        tx.execute(
            "UPDATE checkpoints SET status=?2,updated_at=?3 WHERE id=?1",
            params![checkpoint_id, CheckpointStatus::Approved.as_db_value(), now],
        )?;
        tx.execute(
            "UPDATE stage_failure_requests SET decision=?2,justification=?3,resolved_at=?4,updated_at=?4
             WHERE checkpoint_id=?1",
            params![checkpoint_id, decision, marker, now],
        )?;
        Self::decline_scope_request(tx, checkpoint_id, decision, &now)?;
        let updated = Self::resume_failed_stage(
            tx,
            &current,
            stage,
            &waiting.producer_job_id,
            "The developer edited the candidate; the host checks it before it goes on.",
            &now,
        )?;
        Self::record_approval_receipt(
            tx,
            mandate_persistence::ReceiptInput {
                checkpoint_id,
                pulsation_id: &waiting.pulsation_id,
                purpose: "stage_failure",
                stage: stage.as_db_value(),
                decision,
                state_version: expected_state_version,
                reviewed: Vec::new(),
                confirmed_paths: covered.to_vec(),
                feedback: Some(marker),
            },
        )?;
        Ok(updated)
    }

    /// The developer's text the resumed job must use, by canonical path. It belongs to the last
    /// decision taken on the job: a later "One more round" goes back to the agent's version. A
    /// revision that is missing or changed on disk is refused, never silently dropped.
    pub(super) fn developer_edits_for_job(
        &self,
        db: &Connection,
        job_id: &str,
    ) -> Result<BTreeMap<String, String>, PersistenceServiceError> {
        let last: Option<(String, Option<String>, Option<String>)> = db
            .query_row(
                "SELECT f.checkpoint_id,f.stage_execution_id,f.justification
                   FROM stage_failure_requests f
                   JOIN checkpoints c ON c.id=f.checkpoint_id
                   JOIN jobs j ON j.id=f.job_id
                  WHERE f.job_id=?1 AND f.decision IS NOT NULL AND c.input_revision=j.input_revision
                  ORDER BY f.resolved_at DESC,f.rowid DESC LIMIT 1",
                [job_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((checkpoint_id, Some(execution_id), Some(note))) = last else {
            return Ok(BTreeMap::new());
        };
        let Some(expected) = note.strip_prefix(REVISION_MARKER) else {
            return Ok(BTreeMap::new());
        };
        let bytes = std::fs::read(self.revision_path(&execution_id, &checkpoint_id)?)
            .map_err(|_| invalid("The edited files are no longer available."))?;
        if Sha256Hex::of(&bytes).as_str() != expected {
            return Err(invalid(
                "The edited files changed after they were approved.",
            ));
        }
        let revision: DeveloperRevisionV1 = serde_json::from_slice(&bytes).map_err(runtime)?;
        Ok(revision
            .files
            .into_iter()
            .map(|(path, content)| (path.to_ascii_lowercase(), content))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service() -> (tempfile::TempDir, PersistenceService) {
        let dir = tempfile::tempdir().expect("temporary data directory");
        let service = PersistenceService::initialize(dir.path()).expect("isolated service");
        (dir, service)
    }

    #[test]
    fn an_execution_id_never_leaves_the_candidate_directory() {
        let (_dir, service) = service();
        for id in ["../escape", "..", "", "a/b", "C:\\Windows"] {
            assert!(service.list_staged_candidate_files(id).is_err(), "{id}");
        }
    }

    #[test]
    fn the_mirror_shows_who_wrote_each_file() {
        let (_dir, service) = service();
        let execution = uuid::Uuid::new_v4().to_string();
        let staged = ["src/a.rs", "src/b.rs"].map(|path| {
            (
                RelPath::new(path).expect("relative path"),
                format!("// {path}\n"),
            )
        });
        let edits = BTreeMap::from([("src/b.rs".to_owned(), "// src/b.rs\n".to_owned())]);
        service
            .mirror_staged_outputs(&execution, &staged, &edits)
            .expect("mirror the candidate");
        let files = service
            .list_staged_candidate_files(&execution)
            .expect("read the candidate");
        assert_eq!(
            files
                .iter()
                .map(|file| (file.relative_path.as_str(), file.author_kind.as_str()))
                .collect::<Vec<_>>(),
            [("src/a.rs", "agent"), ("src/b.rs", "developer")]
        );
        assert_eq!(files[0].content, "// src/a.rs\n");
    }

    /// The developer changes one line of what the agent wrote: only that one is theirs, also
    /// after a second edit of the same file.
    #[test]
    fn the_agents_text_is_kept_to_tell_the_developers_lines_apart() {
        let (_dir, service) = service();
        let execution = uuid::Uuid::new_v4().to_string();
        let path = RelPath::new("src/a.rs").expect("relative path");
        let mirror = |text: &str, yours: bool| {
            let edits = if yours {
                BTreeMap::from([("src/a.rs".to_owned(), text.to_owned())])
            } else {
                BTreeMap::new()
            };
            service
                .mirror_staged_outputs(&execution, &[(path.clone(), text.to_owned())], &edits)
                .expect("mirror the candidate");
        };
        mirror("one\ntwo\n", false);
        mirror("one\nmine\n", true);
        mirror("one\nmine again\n", true);
        let kept = service
            .stage_candidate_root(&execution)
            .expect("candidate folder")
            .join(AGENT_TEXTS)
            .join("src")
            .join("a.rs");
        assert_eq!(
            std::fs::read_to_string(kept).expect("the agent's text"),
            "one\ntwo\n"
        );
    }
}
