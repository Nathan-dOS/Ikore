//! Plumbing commit executor with per-project locking, CAS `update-ref`, P6
//! `already_in_head` detection, G3 real-index reconciliation, and durable
//! `git_operations` + `pulsation_commit_state` persistence (Feature 08 M2).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub use super::admission::GitProjectLocks;
use ikore_contracts::git_tool::{
    BranchMode, CommitExecutionOutcomeV1, CommitPlanV1, CommitReceiptEntryV1, CommitReceiptV1,
    GitOperationKind, GitOperationStatus, RuleViolation, format_commit_message, violation_codes,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::events::{AppEvent, AppEventBus};
use crate::persistence_service::{PersistenceService, PersistenceServiceError};
use crate::secret_redactor::SecretRedactor;

use super::plan::{build_commit_plan_for_pulsation, ensure_branch_is_unprotected, today_yyyymmdd};
use super::process::{
    COMMIT_TIMEOUT_SECS, HostBinary, ResolvedHostBinary, STATUS_TIMEOUT_SECS, os_args_owned,
    resolve_host_binary, run_host_command, run_host_command_with_input_and_env,
    validate_executable_path,
};
use super::queue::{begin_git_operation, finish_git_operation};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOperationEvent {
    pub project_id: String,
    pub operation_id: String,
    pub kind: GitOperationKind,
    pub status: GitOperationStatus,
}

struct TempPathsGuard(Vec<PathBuf>);

impl Drop for TempPathsGuard {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

async fn run_git_rw(
    git: &ResolvedHostBinary,
    cwd: &Path,
    args: &[&str],
    timeout_secs: u64,
    redactor: &SecretRedactor,
) -> Result<super::process::CommandOutput, PersistenceServiceError> {
    let owned: Vec<OsString> = args.iter().map(OsString::from).collect();
    let refs = os_args_owned(&owned);
    run_host_command(git, cwd, &refs, false, timeout_secs, redactor)
        .await
        .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))
}

async fn run_git_with_index_and_input(
    git: &ResolvedHostBinary,
    cwd: &Path,
    args: &[OsString],
    index_file: &Path,
    stdin_bytes: Option<&[u8]>,
    redactor: &SecretRedactor,
) -> Result<super::process::CommandOutput, PersistenceServiceError> {
    let refs = os_args_owned(args);
    let idx_os = index_file.as_os_str();
    run_host_command_with_input_and_env(
        git,
        cwd,
        &refs,
        false,
        COMMIT_TIMEOUT_SECS,
        stdin_bytes,
        &[("GIT_INDEX_FILE", idx_os)],
        redactor,
    )
    .await
    .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))
}

fn emit_git_event(
    events: Option<&AppEventBus>,
    project_id: &str,
    operation_id: &str,
    kind: GitOperationKind,
    status: GitOperationStatus,
) {
    if let Some(bus) = events {
        bus.publish(AppEvent::GitOperation(GitOperationEvent {
            project_id: project_id.to_owned(),
            operation_id: operation_id.to_owned(),
            kind,
            status,
        }));
    }
}

async fn wait_for_index_lock_clear(git_dir: &Path) -> bool {
    super::locks::wait_for_status(git_dir).await
}

/// Commits a finished pulsation (`Done`) for `project_id` under host rules using
/// git plumbing (`hash-object`, `update-index`, `write-tree`, `commit-tree`, `update-ref`).
#[allow(clippy::too_many_arguments)]
pub async fn execute_commit_for_pulsation(
    persistence: &PersistenceService,
    locks: &GitProjectLocks,
    events: Option<&AppEventBus>,
    project_id: &str,
    pulsation_id: &str,
    git_override: Option<&Path>,
    external_plan: Option<&CommitPlanV1>,
) -> Result<CommitExecutionOutcomeV1, PersistenceServiceError> {
    let project_id = project_id.trim().to_owned();
    let pulsation_id = pulsation_id.trim().to_owned();
    let project_lock = locks.lock_for(&project_id);
    let _guard = project_lock
        .acquire(super::admission::current(
            super::admission::Priority::Focused,
        ))
        .await;

    let started = Instant::now();
    let rules_record = persistence.get_project_git_rules(&project_id)?;
    let op_id = {
        let db = persistence.connection()?;
        begin_git_operation(
            &db,
            &project_id,
            GitOperationKind::Commit,
            Some(&pulsation_id),
            rules_record.version,
            &rules_record.rules_sha256,
        )?
    };
    emit_git_event(
        events,
        &project_id,
        &op_id,
        GitOperationKind::Commit,
        GitOperationStatus::Running,
    );

    let result = execute_commit_locked(
        persistence,
        events,
        &op_id,
        &project_id,
        &pulsation_id,
        git_override,
        external_plan,
        started,
    )
    .await;

    if let Err(error) = &result {
        if crate::host::disk::full_failure(error) {
            persistence.pause_git_volume(&project_id, &op_id, error)?;
        }
        if let Ok(db) = persistence.connection() {
            let violation = RuleViolation {
                code: "git_execution_error".to_owned(),
                path: None,
                task_id: None,
                message: error.to_string(),
            };
            let _ =
                finish_git_operation(&db, &op_id, GitOperationStatus::Failed, None, &[violation]);
        }
        emit_git_event(
            events,
            &project_id,
            &op_id,
            GitOperationKind::Commit,
            GitOperationStatus::Failed,
        );
    }

    result
}

#[allow(clippy::too_many_arguments)]
async fn execute_commit_locked(
    persistence: &PersistenceService,
    events: Option<&AppEventBus>,
    op_id: &str,
    project_id: &str,
    pulsation_id: &str,
    git_override: Option<&Path>,
    external_plan: Option<&CommitPlanV1>,
    started: Instant,
) -> Result<CommitExecutionOutcomeV1, PersistenceServiceError> {
    let redactor = SecretRedactor::new().map_err(|error| {
        PersistenceServiceError::Runtime(format!("Secret redactor unavailable: {error}"))
    })?;
    let git_bin = match git_override {
        Some(path) => validate_executable_path(path),
        None => resolve_host_binary(HostBinary::Git),
    }
    .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;

    // Build initial plan (may see transient index.lock; retry lock once before blocking).
    let yyyymmdd = today_yyyymmdd();
    let mut built = build_commit_plan_for_pulsation(
        persistence,
        project_id,
        pulsation_id,
        git_override,
        &yyyymmdd,
        external_plan,
    )
    .await?;

    if built
        .preview
        .plan
        .blocking_violations
        .iter()
        .any(|v| v.code == violation_codes::INDEX_LOCKED)
        && let Some(root) = built.repo_root.as_deref()
    {
        let gd = run_git_rw(
            &git_bin,
            root,
            &["rev-parse", "--git-dir"],
            STATUS_TIMEOUT_SECS,
            &redactor,
        )
        .await?;
        if gd.success {
            let raw = PathBuf::from(gd.stdout.trim());
            let git_dir = if raw.is_absolute() {
                raw
            } else {
                root.join(raw)
            };
            if wait_for_index_lock_clear(&git_dir).await {
                built = build_commit_plan_for_pulsation(
                    persistence,
                    project_id,
                    pulsation_id,
                    git_override,
                    &yyyymmdd,
                    external_plan,
                )
                .await?;
            }
        }
    }

    // Check P6 `already_in_head` before blocking or writing anything to git.
    let only_branch_exists_or_none = built
        .preview
        .plan
        .blocking_violations
        .iter()
        .all(|v| v.code == violation_codes::BRANCH_EXISTS);
    if built.preview.already_in_head
        && built.rules_record.enabled
        && only_branch_exists_or_none
        && !built.preview.plan.groups.is_empty()
    {
        let now = chrono::Utc::now().to_rfc3339();
        let mut db = persistence.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE pulsation_commit_state
                SET state='skipped', skip_reason='already_in_head', head_commit=?2, updated_at=?3
              WHERE pulsation_id=?1",
            params![pulsation_id, built.base_head_full, now],
        )?;
        finish_git_operation(
            &tx,
            op_id,
            GitOperationStatus::Succeeded,
            None,
            &built.preview.plan.warnings,
        )?;
        tx.commit()?;
        emit_git_event(
            events,
            project_id,
            op_id,
            GitOperationKind::Commit,
            GitOperationStatus::Succeeded,
        );
        return Ok(CommitExecutionOutcomeV1 {
            operation_id: op_id.to_owned(),
            status: GitOperationStatus::Succeeded,
            receipt: None,
            violations: built.preview.plan.warnings,
            skipped_already_in_head: true,
        });
    }

    let mut blocking = built.preview.plan.blocking_violations.clone();
    let needs_switch = built.rules_record.rules.branch.mode == BranchMode::PerPulsation
        && built.current_branch.as_deref() != Some(built.preview.plan.branch.as_str());
    // Automation must not silently change the developer's checkout. The
    // interactive action below is allowed only after writers have stopped.
    let sky = crate::sky_host::app::sky_app(persistence.database_path());
    let _switch = if needs_switch {
        if super::admission::current(super::admission::Priority::Focused)
            == super::admission::Priority::Background
        {
            blocking.push(RuleViolation {
                code: "branch_switch_required".into(),
                path: None,
                task_id: None,
                message: format!(
                    "Please create or switch to branch {} and click Resume.",
                    built.preview.plan.branch
                ),
            });
            None
        } else {
            let guard = sky.enter_branch_switch_guard(project_id);
            let mut db = persistence.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let activity = crate::sky_host::branch::project_execution_activity(
                &tx,
                project_id,
                sky.transport(),
            )?;
            if activity.blocks_switch() || !super::base::owners(&tx, project_id)?.is_empty() {
                blocking.push(RuleViolation {
                    code: "branch_switch_wait".into(),
                    path: None,
                    task_id: None,
                    message: "Wait for writers to stop and release their files before switching branches.".into(),
                });
            }
            Some(guard)
        }
    } else {
        None
    };
    for blob in &built.blobs {
        if !persistence.can_commit_path(project_id, pulsation_id, &blob.workspace_rel_path)? {
            blocking.push(RuleViolation {
                code: "file_ownership".into(),
                path: Some(blob.workspace_rel_path.clone()),
                task_id: None,
                message: "The latest write belongs to another execution or cannot be verified."
                    .into(),
            });
        }
    }
    if blocking.is_empty() && built.preview.plan.groups.is_empty() {
        blocking.push(RuleViolation {
            code: "empty_commit_plan".to_owned(),
            path: None,
            task_id: None,
            message: "This pulsation produced no published file changes to commit.".to_owned(),
        });
    }

    if !blocking.is_empty() {
        let mut all_violations = blocking;
        all_violations.extend(built.preview.plan.warnings.clone());
        let db = persistence.connection()?;
        finish_git_operation(
            &db,
            op_id,
            GitOperationStatus::Blocked,
            None,
            &all_violations,
        )?;
        emit_git_event(
            events,
            project_id,
            op_id,
            GitOperationKind::Commit,
            GitOperationStatus::Blocked,
        );
        return Ok(CommitExecutionOutcomeV1 {
            operation_id: op_id.to_owned(),
            status: GitOperationStatus::Blocked,
            receipt: None,
            violations: all_violations,
            skipped_already_in_head: false,
        });
    }

    let repo_root = built
        .repo_root
        .as_deref()
        .ok_or_else(|| PersistenceServiceError::Runtime("Repository root missing.".into()))?;
    let plan = &built.preview.plan;
    let rules = &built.rules_record.rules;

    if let Err(violation) = ensure_branch_is_unprotected(&plan.branch, &rules.branch.protected) {
        let db = persistence.connection()?;
        finish_git_operation(
            &db,
            op_id,
            GitOperationStatus::Blocked,
            None,
            std::slice::from_ref(&violation),
        )?;
        emit_git_event(
            events,
            project_id,
            op_id,
            GitOperationKind::Commit,
            GitOperationStatus::Blocked,
        );
        return Ok(CommitExecutionOutcomeV1 {
            operation_id: op_id.to_owned(),
            status: GitOperationStatus::Blocked,
            receipt: None,
            violations: vec![violation],
            skipped_already_in_head: false,
        });
    }

    // Step G2: checkout/create pulsation branch cleanly without touching working tree files.
    if needs_switch {
        let switch_out = run_git_rw(
            &git_bin,
            repo_root,
            &["switch", "-c", &plan.branch],
            COMMIT_TIMEOUT_SECS,
            &redactor,
        )
        .await?;
        if !switch_out.success {
            return Err(PersistenceServiceError::Runtime(format!(
                "Failed to switch to branch {}: {}",
                plan.branch,
                switch_out.stderr.trim()
            )));
        }
    }
    drop(_switch);

    let git_dir_out = run_git_rw(
        &git_bin,
        repo_root,
        &["rev-parse", "--git-dir"],
        STATUS_TIMEOUT_SECS,
        &redactor,
    )
    .await?;
    if !git_dir_out.success {
        return Err(PersistenceServiceError::Runtime(
            "Failed to resolve .git directory.".into(),
        ));
    }
    let raw_git_dir = PathBuf::from(git_dir_out.stdout.trim());
    let git_dir = if raw_git_dir.is_absolute() {
        raw_git_dir
    } else {
        repo_root.join(raw_git_dir)
    };
    let ikore_tmp_dir = git_dir.join("ikore");
    std::fs::create_dir_all(&ikore_tmp_dir)?;

    let ref_name = format!("refs/heads/{}", plan.branch);
    let initial_tip_out = run_git_rw(
        &git_bin,
        repo_root,
        &["rev-parse", "-q", "--verify", &ref_name],
        STATUS_TIMEOUT_SECS,
        &redactor,
    )
    .await?;
    let mut tip_sha: Option<String> = if initial_tip_out.success {
        let s = initial_tip_out.stdout.trim().to_owned();
        (!s.is_empty()).then_some(s)
    } else {
        None
    };

    let blob_by_rel: BTreeMap<&str, &super::validate::PlannedBlob> = built
        .blobs
        .iter()
        .map(|b| (b.workspace_rel_path.as_str(), b))
        .collect();

    let author_identity = built
        .author_name
        .as_deref()
        .zip(built.author_email.as_deref());

    let mut temp_guard = TempPathsGuard(Vec::new());
    let mut committed_entries = Vec::with_capacity(plan.groups.len());
    // Track final committed blob SHA & mode per repo_path for G3 real-index reconciliation.
    let mut final_blobs: Vec<(String, Option<String>, String, String)> = Vec::new();

    // Base tree blobs per repo_path (for G3 comparison).
    let mut base_tree_blobs: BTreeMap<String, String> = BTreeMap::new();
    if let Some(base_head) = built.base_head_full.as_deref() {
        for blob in &built.blobs {
            if let Some((_mode, oid)) =
                read_tree_mode_and_oid(&git_bin, repo_root, base_head, &blob.repo_path, &redactor)
                    .await?
            {
                base_tree_blobs.insert(blob.repo_path.clone(), oid);
            }
        }
    }

    for (idx, group) in plan.groups.iter().enumerate() {
        let tmp_index = ikore_tmp_dir.join(format!("index-{op_id}-{idx}"));
        let tmp_msg = ikore_tmp_dir.join(format!("msg-{op_id}-{idx}.txt"));
        let _ = std::fs::remove_file(&tmp_index);
        temp_guard.0.push(tmp_index.clone());
        temp_guard.0.push(tmp_msg.clone());

        if let Some(current_tip) = tip_sha.as_deref() {
            let read_tree = run_git_with_index_and_input(
                &git_bin,
                repo_root,
                &[OsString::from("read-tree"), OsString::from(current_tip)],
                &tmp_index,
                None,
                &redactor,
            )
            .await?;
            if !read_tree.success {
                return Err(PersistenceServiceError::Runtime(format!(
                    "git read-tree failed: {}",
                    read_tree.stderr.trim()
                )));
            }
        }

        let mut group_lines = 0usize;
        let mut group_changed_repo_paths: Vec<String> = Vec::with_capacity(group.paths.len());
        for rel_path in &group.paths {
            let blob = blob_by_rel.get(rel_path.as_str()).ok_or_else(|| {
                PersistenceServiceError::Runtime(format!(
                    "Missing blob snapshot for planned path {rel_path}."
                ))
            })?;
            group_lines += blob.added_lines + blob.removed_lines;
            group_changed_repo_paths.push(blob.repo_path.clone());

            let mode = if let Some(current_tip) = tip_sha.as_deref() {
                read_tree_mode_and_oid(&git_bin, repo_root, current_tip, &blob.repo_path, &redactor)
                    .await?
                    .map(|(m, _)| m)
                    .unwrap_or_else(|| "100644".to_owned())
            } else {
                "100644".to_owned()
            };

            let hash_out = run_host_command_with_input_and_env(
                &git_bin,
                repo_root,
                &[
                    OsStr::new("hash-object"),
                    OsStr::new("-w"),
                    OsStr::new("--path"),
                    OsStr::new(&blob.repo_path),
                    OsStr::new("--stdin"),
                ],
                false,
                COMMIT_TIMEOUT_SECS,
                Some(&blob.content_bytes),
                &[],
                &redactor,
            )
            .await
            .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
            if !hash_out.success {
                return Err(PersistenceServiceError::Runtime(format!(
                    "git hash-object failed for {}: {}",
                    blob.repo_path,
                    hash_out.stderr.trim()
                )));
            }
            let blob_oid = hash_out.stdout.trim().to_owned();
            let cacheinfo = format!("{mode},{blob_oid},{}", blob.repo_path);
            let update_idx = run_git_with_index_and_input(
                &git_bin,
                repo_root,
                &[
                    OsString::from("update-index"),
                    OsString::from("--add"),
                    OsString::from("--cacheinfo"),
                    OsString::from(cacheinfo),
                ],
                &tmp_index,
                None,
                &redactor,
            )
            .await?;
            if !update_idx.success {
                return Err(PersistenceServiceError::Runtime(format!(
                    "git update-index failed for {}: {}",
                    blob.repo_path,
                    update_idx.stderr.trim()
                )));
            }
            let base_oid = base_tree_blobs.get(&blob.repo_path).cloned();
            final_blobs.push((blob.repo_path.clone(), base_oid, mode, blob_oid));
        }

        let write_tree = run_git_with_index_and_input(
            &git_bin,
            repo_root,
            &[OsString::from("write-tree")],
            &tmp_index,
            None,
            &redactor,
        )
        .await?;
        if !write_tree.success {
            return Err(PersistenceServiceError::Runtime(format!(
                "git write-tree failed: {}",
                write_tree.stderr.trim()
            )));
        }
        let tree_sha = write_tree.stdout.trim().to_owned();

        let base_message = format_commit_message(group, &rules.message, author_identity);
        let (message, qualified_publication_ids) = resolve_sky_publication_trailers_for_group(
            persistence,
            project_id,
            &plan.branch,
            repo_root,
            &git_bin,
            tip_sha.as_deref(),
            &tree_sha,
            &group_changed_repo_paths,
            &base_message,
        )
        .await?;
        std::fs::write(&tmp_msg, message.as_bytes())?;

        let mut commit_args = vec![OsString::from("commit-tree"), OsString::from(&tree_sha)];
        if let Some(parent_sha) = tip_sha.as_deref() {
            commit_args.push(OsString::from("-p"));
            commit_args.push(OsString::from(parent_sha));
        }
        commit_args.push(OsString::from("-F"));
        commit_args.push(tmp_msg.as_os_str().to_owned());

        let commit_out = run_git_with_index_and_input(
            &git_bin,
            repo_root,
            &commit_args,
            &tmp_index,
            None,
            &redactor,
        )
        .await?;
        if !commit_out.success {
            return Err(PersistenceServiceError::Runtime(format!(
                "git commit-tree failed: {}",
                commit_out.stderr.trim()
            )));
        }
        let new_commit_sha = commit_out.stdout.trim().to_owned();

        let expected_old = tip_sha
            .as_deref()
            .unwrap_or("0000000000000000000000000000000000000000");
        // Mark the upcoming commit BEFORE `update-ref` so the live HEAD watcher never races
        // with `.git/refs/heads/<branch>` notification and treats an app commit as external (`4-Q94`).
        let sky_app = crate::sky_host::app::sky_app(persistence.database_path());
        sky_app.attach_persistence(persistence.clone());
        sky_app.mark_app_commit_head(project_id, &plan.branch, &new_commit_sha);

        let update_ref = run_git_rw(
            &git_bin,
            repo_root,
            &["update-ref", &ref_name, &new_commit_sha, expected_old],
            COMMIT_TIMEOUT_SECS,
            &redactor,
        )
        .await?;
        if !update_ref.success {
            sky_app.unmark_app_commit_head(project_id, &plan.branch, &new_commit_sha);
            return Err(PersistenceServiceError::Runtime(format!(
                "Concurrent ref change blocked update-ref on {ref_name}: {}",
                update_ref.stderr.trim()
            )));
        }

        persistence.acknowledge_checkout_commit(project_id, &plan.branch, &new_commit_sha)?;
        // Bind qualifying Sky publication receipts strictly AFTER `update-ref` succeeds (`4-Q81`).
        if !qualified_publication_ids.is_empty() {
            let db = persistence.connection()?;
            crate::sky_host::git_state::bind_publication_receipts_to_commit(
                &db,
                &qualified_publication_ids,
                &new_commit_sha,
            )?;
        }

        tip_sha = Some(new_commit_sha.clone());
        committed_entries.push(CommitReceiptEntryV1 {
            sha: new_commit_sha,
            message,
            files: group.paths.clone(),
            lines: group_lines,
            task_ids: group.task_ids.clone(),
        });
    }

    drop(temp_guard);

    // Step G3: reconcile real index ONLY where its current blob matches baseline (or absent).
    let mut warnings = built.preview.plan.warnings.clone();
    // Keep only the latest entry per repo_path in `final_blobs`.
    let mut reconciled_map: BTreeMap<String, (Option<String>, String, String)> = BTreeMap::new();
    for (repo_path, base_oid, mode, new_oid) in final_blobs {
        reconciled_map.insert(repo_path, (base_oid, mode, new_oid));
    }
    for (repo_path, (base_oid, mode, new_oid)) in reconciled_map {
        let stage_out = run_git_rw(
            &git_bin,
            repo_root,
            &["ls-files", "-s", "--", &repo_path],
            STATUS_TIMEOUT_SECS,
            &redactor,
        )
        .await?;
        let current_index_oid = if stage_out.success {
            stage_out
                .stdout
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .map(str::to_owned)
        } else {
            None
        };

        if current_index_oid == base_oid {
            let cacheinfo = format!("{mode},{new_oid},{repo_path}");
            let upd = run_git_rw(
                &git_bin,
                repo_root,
                &["update-index", "--add", "--cacheinfo", &cacheinfo],
                COMMIT_TIMEOUT_SECS,
                &redactor,
            )
            .await?;
            if !upd.success {
                warnings.push(RuleViolation {
                    code: "index_refresh_warning".to_owned(),
                    path: Some(repo_path),
                    task_id: None,
                    message: format!("Failed to update real index: {}", upd.stderr.trim()),
                });
            }
        } else {
            warnings.push(RuleViolation {
                code: "index_modified_by_user".to_owned(),
                path: Some(repo_path.clone()),
                task_id: None,
                message: format!("Left developer-staged index entry untouched for {repo_path}."),
            });
        }
    }
    let _ = run_git_rw(
        &git_bin,
        repo_root,
        &["update-index", "-q", "--refresh"],
        STATUS_TIMEOUT_SECS,
        &redactor,
    )
    .await;

    let git_version = run_git_rw(
        &git_bin,
        repo_root,
        &["--version"],
        STATUS_TIMEOUT_SECS,
        &redactor,
    )
    .await
    .ok()
    .and_then(|o| o.success.then(|| o.stdout.trim().to_owned()))
    .unwrap_or_else(|| "git".to_owned());

    let head_commit = tip_sha.unwrap_or_default();
    let receipt = CommitReceiptV1 {
        project_id: project_id.to_owned(),
        pulsation_id: pulsation_id.to_owned(),
        branch: plan.branch.clone(),
        base_head: built.base_head_full.unwrap_or_default(),
        commits: committed_entries,
        rules_version: built.rules_record.version,
        rules_sha256: built.rules_record.rules_sha256.clone(),
        git_version,
        warnings: warnings.clone(),
        duration_ms: started.elapsed().as_millis() as u64,
    };
    let receipt_json = serde_json::to_string(&receipt).map_err(|error| {
        PersistenceServiceError::Runtime(format!("Failed to serialize CommitReceiptV1: {error}"))
    })?;
    let now = chrono::Utc::now().to_rfc3339();
    {
        let mut db = persistence.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE pulsation_commit_state
                SET state='committed', skip_reason=NULL, branch=?2, head_commit=?3, updated_at=?4
              WHERE pulsation_id=?1",
            params![pulsation_id, plan.branch, head_commit, now],
        )?;
        finish_git_operation(
            &tx,
            op_id,
            GitOperationStatus::Succeeded,
            Some(&receipt_json),
            &warnings,
        )?;
        tx.commit()?;
    }

    emit_git_event(
        events,
        project_id,
        op_id,
        GitOperationKind::Commit,
        GitOperationStatus::Succeeded,
    );

    Ok(CommitExecutionOutcomeV1 {
        operation_id: op_id.to_owned(),
        status: GitOperationStatus::Succeeded,
        receipt: Some(receipt),
        violations: warnings,
        skipped_already_in_head: false,
    })
}

async fn read_tree_mode_and_oid(
    git: &ResolvedHostBinary,
    repo_root: &Path,
    treeish: &str,
    repo_path: &str,
    redactor: &SecretRedactor,
) -> Result<Option<(String, String)>, PersistenceServiceError> {
    let out = run_git_rw(
        git,
        repo_root,
        &["ls-tree", treeish, "--", repo_path],
        STATUS_TIMEOUT_SECS,
        redactor,
    )
    .await?;
    if !out.success {
        return Ok(None);
    }
    let Some(line) = out.stdout.lines().next() else {
        return Ok(None);
    };
    let mut parts = line.split_whitespace();
    let mode = parts.next().map(str::to_owned);
    let _kind = parts.next();
    let oid = parts.next().map(str::to_owned);
    Ok(mode.zip(oid))
}

/// Evaluates unbound local Sky publication receipts against `tree_sha` and appends qualifying
/// `Ikore-Publication: <id>` trailers to `base_message` (`BS-R14`, `4-Q81`).
#[allow(clippy::too_many_arguments)]
async fn resolve_sky_publication_trailers_for_group(
    persistence: &PersistenceService,
    project_id: &str,
    branch: &str,
    repo_root: &Path,
    git_bin: &ResolvedHostBinary,
    tip_sha: Option<&str>,
    tree_sha: &str,
    group_changed_repo_paths: &[String],
    base_message: &str,
) -> Result<(String, Vec<String>), PersistenceServiceError> {
    let unbound = {
        let db = persistence.connection()?;
        crate::sky_host::git_state::load_unbound_publication_receipts(&db, project_id, branch)?
    };
    if unbound.is_empty() {
        return Ok((base_message.to_owned(), Vec::new()));
    }

    let git_path = git_bin.path.clone();
    let repo_owned = repo_root.to_path_buf();
    let tip_owned = tip_sha.map(str::to_owned);
    let tree_owned = tree_sha.to_owned();
    let changed_owned = group_changed_repo_paths.to_vec();
    let msg_owned = base_message.to_owned();

    tokio::task::spawn_blocking(
        move || -> Result<(String, Vec<String>), PersistenceServiceError> {
            let runner = crate::sky_host::git_runner::CoreGitRunner::with_executable(&git_path)
                .map_err(|error| PersistenceServiceError::Runtime(error.message))?;

            let mut eligible = Vec::new();
            for receipt in unbound {
                let ancestor_ok = if receipt.base_oid.is_empty() {
                    true
                } else if let Some(tip) = tip_owned.as_deref() {
                    ikore_sky::git_branch::is_commit_ancestor(
                        &runner,
                        &repo_owned,
                        &receipt.base_oid,
                        tip,
                    )
                    .map_err(|error| PersistenceServiceError::Runtime(error.message))?
                } else {
                    false
                };
                if ancestor_ok {
                    eligible.push(receipt);
                }
            }
            if eligible.is_empty() {
                return Ok((msg_owned, Vec::new()));
            }

            let mut receipt_paths = BTreeSet::new();
            for receipt in &eligible {
                for (path, _) in &receipt.path_blobs {
                    receipt_paths.insert(path.clone());
                }
            }
            let paths_vec: Vec<String> = receipt_paths.into_iter().collect();
            let group_tree_blobs = ikore_sky::git_branch::list_tree_blobs(
                &runner,
                &repo_owned,
                &tree_owned,
                &paths_vec,
            )
            .map_err(|error| PersistenceServiceError::Runtime(error.message))?;

            let mut already_in_history = Vec::new();
            if let Some(tip) = tip_owned.as_deref() {
                let has_empty_base = eligible.iter().any(|r| r.base_oid.is_empty());
                if has_empty_base {
                    already_in_history =
                        ikore_sky::git_branch::list_publication_trailers_in_history(
                            &runner,
                            &repo_owned,
                            None,
                            tip,
                        )
                        .map_err(|error| PersistenceServiceError::Runtime(error.message))?;
                } else {
                    let mut distinct_bases = BTreeSet::new();
                    for receipt in &eligible {
                        distinct_bases.insert(receipt.base_oid.as_str());
                    }
                    let mut seen = BTreeSet::new();
                    for base in distinct_bases {
                        let ids = ikore_sky::git_branch::list_publication_trailers_in_history(
                            &runner,
                            &repo_owned,
                            Some(base),
                            tip,
                        )
                        .map_err(|error| PersistenceServiceError::Runtime(error.message))?;
                        for id in ids {
                            if seen.insert(id.clone()) {
                                already_in_history.push(id);
                            }
                        }
                    }
                }
            }

            let qualified = ikore_sky::git_branch::qualifying_publication_ids(
                &group_tree_blobs,
                &changed_owned,
                &eligible,
                &already_in_history,
            );
            let updated = ikore_sky::git_branch::append_publication_trailers(
                &msg_owned,
                &group_tree_blobs,
                &changed_owned,
                &eligible,
                &already_in_history,
            );
            Ok((updated, qualified))
        },
    )
    .await
    .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?
}

impl PersistenceService {
    /// Read-only commit preview for `pulsation_id` (Settings › Git M2).
    pub async fn preview_commit_for_pulsation(
        &self,
        project_id: &str,
        pulsation_id: &str,
    ) -> Result<ikore_contracts::git_tool::GitCommitPreviewV1, PersistenceServiceError> {
        let built = build_commit_plan_for_pulsation(
            self,
            project_id,
            pulsation_id,
            None,
            &today_yyyymmdd(),
            None,
        )
        .await?;
        Ok(built.preview)
    }

    /// Reads the `pulsation_commit_state` queue state row for `pulsation_id`, if present.
    pub fn get_pulsation_commit_state(
        &self,
        pulsation_id: &str,
    ) -> Result<Option<String>, PersistenceServiceError> {
        let db = self.connection()?;
        let state = db
            .query_row(
                "SELECT state FROM pulsation_commit_state WHERE pulsation_id=?1",
                [pulsation_id.trim()],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(state)
    }
}
