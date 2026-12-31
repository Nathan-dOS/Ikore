//! Host integration for app-initiated branch switching (`BS-R01`–`BS-R05`, `FD6`, `4-Q76`, `4-Q82`, `4-Q85`, `4-Q86`).

use std::path::Path;

use ikore_contracts::custom_pipeline::{CustomPipelineDefinitionV1, PipelineStep, StepTransport};
use ikore_sky::git_branch::{
    BranchInventory, BranchSwitchError, BranchSwitchErrorCode, BranchSwitchOutcome,
    BranchSwitchPreview, CheckoutExecutionActivity, DirtyWorktreeAction, GitRunner,
    SkyGitHostContext, WatcherControl, execute_branch_switch_with, list_branches_grouped_with,
    prepare_branch_switch_with, read_current_branch_name, read_head_oid,
    validate_new_branch_name_with,
};
use ikore_sky::human_edits::HumanEditStore;
use ikore_sky::index::{open_sky_index, prune_retired_generations};
use rusqlite::Connection;

use crate::custom_pipelines::{PipelineRunStatus, StepRunStatus};
use crate::persistence_service::{JobStatus, PersistenceServiceError, PulsationStatus};

use super::app::SkyApp;
use super::listener::SkyTransportHost;

/// Classification of an execution row for branch-switching rules (`FD6`, `4-Q76`, `4-Q92`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionActivityClass {
    /// Actively writing to the checkout; blocks branch switches (`pulsation_running`).
    WritingRunning,
    /// Paused or holding uncommitted checkout work; allows switch preview with
    /// `stash_allowed = false` and rejects `StashAndSwitch` with `execution_holds_files`.
    HoldsFiles,
    /// Running without write access to the checkout; does not block branch switches and has its
    /// Sky token revoked when the branch changes (`E2`).
    ReadOnlyRunning,
    /// Inactive or terminal execution; does not block switching or stashing.
    Inactive,
}

/// Returns `true` when a `jobs.kind` value can write code, artifacts, or Observatory files
/// into the project checkout (`4-Q92`).
pub(crate) fn job_kind_writes_checkout(kind: &str) -> bool {
    match kind {
        // Background read-only / index maintenance jobs never write to the working tree.
        "prepare_context" | "brownfield_map" | "brownfield_resolve" => false,
        // Pulsation stages (`run_stage::*`), legacy stage markers, and `learning_report` (which
        // holds Sky Observatory write grants per `4-Q62`) write to the checkout.
        other if other.starts_with("run_stage::") => true,
        "run_stage" | "stage_run" | "learning_report" | "user_task" => true,
        // Conservative default: an unknown job kind is treated as writing rather than silently
        // allowing a concurrent branch switch.
        _ => true,
    }
}

/// Exhaustively classifies a [`PulsationStatus`] without a wildcard arm so adding a variant fails
/// compilation (`4-Q92`).
pub fn classify_pulsation_status(status: PulsationStatus) -> ExecutionActivityClass {
    match status {
        PulsationStatus::Idle | PulsationStatus::Done | PulsationStatus::Failed => {
            ExecutionActivityClass::Inactive
        }
        // Any checkpoint (HITL, clarification, quota wait, stage failure, or base_changed)
        // holds uncommitted files in the checkout until resolved (`4-Q92`).
        PulsationStatus::Checkpoint => ExecutionActivityClass::HoldsFiles,
        // Conservative (`4-Q92`): `Planning` and `Running` pulsations may be transitioning
        // between stages or awaiting claim right after HITL approval/retry while earlier stages
        // already modified checkout files. Active writing itself is blocked via
        // `classify_job_status(JobStatus::Running, true)`.
        PulsationStatus::Planning | PulsationStatus::Running => ExecutionActivityClass::HoldsFiles,
    }
}

/// Exhaustively classifies a [`JobStatus`] without a wildcard arm so adding a variant fails
/// compilation (`4-Q92`).
pub fn classify_job_status(status: JobStatus, writes_checkout: bool) -> ExecutionActivityClass {
    match status {
        JobStatus::Pending | JobStatus::Done | JobStatus::Failed => {
            ExecutionActivityClass::Inactive
        }
        JobStatus::Running => {
            if writes_checkout {
                ExecutionActivityClass::WritingRunning
            } else {
                ExecutionActivityClass::ReadOnlyRunning
            }
        }
        // An interrupted job (stage failure checkpoint, shutdown, or base_changed) holds
        // checkout files until retried or aborted (`4-Q92`).
        JobStatus::Interrupted => ExecutionActivityClass::HoldsFiles,
    }
}

/// Exhaustively classifies a [`PipelineRunStatus`] without a wildcard arm so adding a variant
/// fails compilation (`4-Q92`).
pub fn classify_pipeline_run_status(status: PipelineRunStatus) -> ExecutionActivityClass {
    match status {
        // Active steps inside a `Running` pipeline are classified individually by
        // `classify_step_run_status`, so a pipeline executing only a read-only step neither
        // blocks branch switching nor disables stashing (`4-Q76`, `4-Q92`).
        PipelineRunStatus::Queued
        | PipelineRunStatus::Running
        | PipelineRunStatus::Done
        | PipelineRunStatus::Failed
        | PipelineRunStatus::Cancelled => ExecutionActivityClass::Inactive,
        PipelineRunStatus::WaitingGate | PipelineRunStatus::Interrupted => {
            ExecutionActivityClass::HoldsFiles
        }
    }
}

/// Exhaustively classifies a [`StepRunStatus`] without a wildcard arm so adding a variant fails
/// compilation (`4-Q92`).
pub fn classify_step_run_status(
    status: StepRunStatus,
    writes_checkout: bool,
) -> ExecutionActivityClass {
    match status {
        StepRunStatus::Queued
        | StepRunStatus::Passed
        | StepRunStatus::Rejected
        | StepRunStatus::Done
        | StepRunStatus::Failed
        | StepRunStatus::Cancelled => ExecutionActivityClass::Inactive,
        StepRunStatus::WaitingGate | StepRunStatus::Interrupted => {
            ExecutionActivityClass::HoldsFiles
        }
        StepRunStatus::Running => {
            if writes_checkout {
                ExecutionActivityClass::WritingRunning
            } else {
                ExecutionActivityClass::ReadOnlyRunning
            }
        }
    }
}

fn tally_activity(activity: &mut CheckoutExecutionActivity, class: ExecutionActivityClass) {
    match class {
        ExecutionActivityClass::WritingRunning => activity.writing_running += 1,
        ExecutionActivityClass::HoldsFiles => activity.paused_holding_files += 1,
        ExecutionActivityClass::ReadOnlyRunning => activity.read_only_running += 1,
        ExecutionActivityClass::Inactive => {}
    }
}

/// Computes [`CheckoutExecutionActivity`] for `project_id` from durable `ikore.db` rows
/// and live `SkyTransportHost` steps using exhaustive status classification (`FD6`, `4-Q76`, `4-Q92`).
pub fn project_execution_activity(
    db: &Connection,
    project_id: &str,
    transport: &SkyTransportHost,
) -> Result<CheckoutExecutionActivity, PersistenceServiceError> {
    let mut activity = CheckoutExecutionActivity::default();

    // 1. Pulsations: classify every persisted `PulsationStatus` exhaustively.
    {
        let mut stmt = db.prepare("SELECT status FROM pulsations WHERE project_id = ?1")?;
        let rows = stmt.query_map([project_id], |row| row.get::<_, String>(0))?;
        for row in rows {
            let raw = row?;
            // Unknown DB status values fall on the safe side (`HoldsFiles`) rather than silent skip.
            let class = PulsationStatus::from_db_value(&raw)
                .map(classify_pulsation_status)
                .unwrap_or(ExecutionActivityClass::HoldsFiles);
            tally_activity(&mut activity, class);
        }
    }

    // 2. Jobs: classify every persisted `JobStatus` exhaustively with write capability by `kind`.
    {
        let mut stmt = db.prepare(
            "SELECT j.kind, j.status
             FROM jobs j
             LEFT JOIN pulsations p ON p.id = j.pulsation_id
             WHERE COALESCE(j.project_id, p.project_id) = ?1",
        )?;
        let rows = stmt.query_map([project_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (kind, raw_status) = row?;
            let writes = job_kind_writes_checkout(&kind);
            let class = JobStatus::from_db_value(&raw_status)
                .map(|status| classify_job_status(status, writes))
                .unwrap_or(ExecutionActivityClass::HoldsFiles);
            tally_activity(&mut activity, class);
        }
    }

    // 3. Custom pipeline runs: classify every persisted `PipelineRunStatus` exhaustively.
    {
        let mut stmt =
            db.prepare("SELECT status FROM custom_pipeline_runs WHERE project_id = ?1")?;
        let rows = stmt.query_map([project_id], |row| row.get::<_, String>(0))?;
        for row in rows {
            let raw = row?;
            let class = PipelineRunStatus::parse(&raw)
                .map(classify_pipeline_run_status)
                .unwrap_or(ExecutionActivityClass::HoldsFiles);
            tally_activity(&mut activity, class);
        }
    }

    // 4. Custom pipeline step runs: inspect the latest attempt of each `(run_id, step_index)` so
    //    resumed-and-finished runs do not keep counting an older `interrupted` attempt, while any
    //    still-running step process always counts even after run cancellation.
    {
        let mut stmt = db.prepare(
            "SELECT s.status, s.kind, s.step_id, r.resolved_definition_json
             FROM custom_pipeline_step_runs s
             JOIN custom_pipeline_runs r ON r.id = s.run_id
             WHERE r.project_id = ?1
               AND (
                   s.status = 'running'
                   OR s.attempt = (
                       SELECT MAX(s2.attempt)
                       FROM custom_pipeline_step_runs s2
                       WHERE s2.run_id = s.run_id AND s2.step_index = s.step_index
                   )
               )",
        )?;
        let rows = stmt.query_map([project_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (raw_status, kind, step_id, def_json) = row?;
            let writes = step_writes_checkout(&kind, &step_id, &def_json);
            let class = StepRunStatus::parse(&raw_status)
                .map(|status| classify_step_run_status(status, writes))
                .unwrap_or(ExecutionActivityClass::HoldsFiles);
            tally_activity(&mut activity, class);
        }
    }

    activity.paused_holding_files += crate::git_tool::base::owners(db, project_id)?.len();
    activity.read_only_running += transport.active_read_only_steps(project_id);

    Ok(activity)
}

pub(crate) fn is_writing_pipeline_step(kind: &str, step_id: &str, definition_json: &str) -> bool {
    step_writes_checkout(kind, step_id, definition_json)
}

fn step_writes_checkout(kind: &str, step_id: &str, definition_json: &str) -> bool {
    if kind == "gate" {
        return false;
    }
    if let Ok(def) = serde_json::from_str::<CustomPipelineDefinitionV1>(definition_json)
        && let Some(step) = def.steps.iter().find(|step| step.id() == step_id)
    {
        return match step {
            PipelineStep::Gate(_) => false,
            PipelineStep::HostTool(_) => true,
            PipelineStep::Canonical(canonical) => !canonical.role.is_no_tools_no_repo(),
            PipelineStep::Agent(agent) => {
                let sky_writes = agent.sky.as_deref().is_some_and(|grant| {
                    !grant.propose_star_kinds.is_empty()
                        || !grant.delete_star_kinds.is_empty()
                        || !grant.structure_types.is_empty()
                });
                match agent.agent.transport {
                    StepTransport::Cli => true,
                    StepTransport::Api => sky_writes,
                }
            }
        };
    }
    matches!(kind, "agent" | "host_tool" | "canonical")
}

impl SkyApp {
    /// Lists local and remote branches for `workspace_root` using the shared `CoreGitRunner` (`BS-R01`, `4-Q78`, `4-Q95`).
    pub fn list_branches(
        &self,
        workspace_root: &Path,
    ) -> Result<BranchInventory, BranchSwitchError> {
        let git = self.shared_git_runner()?;
        list_branches_grouped_with(git, workspace_root)
    }

    /// Validates a new branch name against Git ref rules and collisions (`BS-R01`, `4-Q86`, `4-Q95`).
    pub fn validate_new_branch_name(
        &self,
        workspace_root: &Path,
        name: &str,
        existing_branches: &[String],
    ) -> Result<(), BranchSwitchError> {
        let git = self.shared_git_runner()?;
        validate_new_branch_name_with(git, workspace_root, name, existing_branches)
    }

    /// Creates a new local branch at the current HEAD after validating the name and checking that
    /// no writing execution is running (`BS-R01`, `4-Q101`).
    pub fn create_branch(
        &self,
        project_id: &str,
        workspace_root: &Path,
        name: &str,
    ) -> Result<String, BranchSwitchError> {
        let git = self.shared_git_runner()?;
        let guard_arc = self.project_branch_lock(project_id);
        let _project_guard = guard_arc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _switch_guard = self.enter_branch_switch_guard(project_id);

        let db = ikore_terminal::history::open(self.db_path()).map_err(|_| BranchSwitchError {
            code: BranchSwitchErrorCode::IndexUnavailable,
            message: "The Sky index is not ready.".to_owned(),
        })?;
        let activity =
            project_execution_activity(&db, project_id, self.transport()).map_err(|_| {
                BranchSwitchError {
                    code: BranchSwitchErrorCode::IndexUnavailable,
                    message: "The Sky index is not ready.".to_owned(),
                }
            })?;
        if activity.blocks_switch() {
            return Err(BranchSwitchError {
                code: BranchSwitchErrorCode::PulsationRunning,
                message: ikore_sky::git_branch::PULSATION_RUNNING_MESSAGE.to_owned(),
            });
        }
        let inventory = list_branches_grouped_with(git, workspace_root)?;
        let mut existing = inventory.local_branches;
        existing.extend(inventory.remote_branches);
        let trimmed = name.trim();
        validate_new_branch_name_with(git, workspace_root, trimmed, &existing)?;
        let out = git.run(workspace_root, &["branch", "--", trimmed], None, false)?;
        if !out.success {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return Err(BranchSwitchError {
                code: BranchSwitchErrorCode::SwitchFailed,
                message: if stderr.is_empty() {
                    format!("Failed to create branch {trimmed}.")
                } else {
                    stderr
                },
            });
        }
        Ok(trimmed.to_owned())
    }

    /// Prepares a branch switch preview for `project_id`, computing [`CheckoutExecutionActivity`]
    /// from `ikore.db` and `SkyTransportHost` (`BS-R02`, `4-Q76`, `4-Q85`, `4-Q95`).
    pub fn prepare_branch_switch(
        &self,
        project_id: &str,
        workspace_root: &Path,
        target_branch: &str,
    ) -> Result<BranchSwitchPreview, BranchSwitchError> {
        let git = self.shared_git_runner()?;
        self.prepare_branch_switch_with_runner(project_id, workspace_root, target_branch, git)
    }

    /// Variant accepting an explicit [`GitRunner`] (used by tests to inject failures or doubles).
    pub fn prepare_branch_switch_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        target_branch: &str,
        git: &dyn GitRunner,
    ) -> Result<BranchSwitchPreview, BranchSwitchError> {
        let db = ikore_terminal::history::open(self.db_path()).map_err(|_| BranchSwitchError {
            code: BranchSwitchErrorCode::IndexUnavailable,
            message: "The Sky index is not ready.".to_owned(),
        })?;
        let activity =
            project_execution_activity(&db, project_id, self.transport()).map_err(|_| {
                BranchSwitchError {
                    code: BranchSwitchErrorCode::IndexUnavailable,
                    message: "The Sky index is not ready.".to_owned(),
                }
            })?;
        let branch = read_current_branch_name(git, workspace_root).unwrap_or_default();
        let head_oid = read_head_oid(git, workspace_root).unwrap_or_default();
        let mut handle =
            open_sky_index(self.index_dir(), project_id).map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        let mut edits = self
            .human_edits_map()
            .get(&(project_id.to_owned(), branch, head_oid))
            .cloned()
            .unwrap_or_else(HumanEditStore::new);
        let pinned = self.transport().pinned_generations(project_id);
        let mut ctx =
            SkyGitHostContext::new(project_id, workspace_root, &mut handle, &mut edits, git);
        ctx.pinned_generations = &pinned;
        prepare_branch_switch_with(&mut ctx, target_branch, activity)
    }

    /// Executes a confirmed branch switch under the exclusive project guard (`BS-R03`–`BS-R05`, `4-Q76`, `4-Q82`, `4-Q93`, `4-Q95`).
    pub fn execute_branch_switch(
        &self,
        project_id: &str,
        workspace_root: &Path,
        preview: &BranchSwitchPreview,
        dirty_action: Option<DirtyWorktreeAction>,
        watchers: &mut dyn WatcherControl,
    ) -> Result<BranchSwitchOutcome, BranchSwitchError> {
        let git = self.shared_git_runner()?;
        self.execute_branch_switch_with_runner(
            project_id,
            workspace_root,
            preview,
            dirty_action,
            watchers,
            git,
        )
    }

    /// Variant accepting an explicit [`GitRunner`] so tests can inject real `git switch` failures.
    pub fn execute_branch_switch_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        preview: &BranchSwitchPreview,
        dirty_action: Option<DirtyWorktreeAction>,
        watchers: &mut dyn WatcherControl,
        git: &dyn GitRunner,
    ) -> Result<BranchSwitchOutcome, BranchSwitchError> {
        let guard_arc = self.project_branch_lock(project_id);
        let _project_guard = guard_arc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // 4-Q93: signal switching BEFORE checking execution activity under an immediate SQLite
        // transaction so no claim transaction can commit a new writing job/step after our check.
        let _switch_guard = self.enter_branch_switch_guard(project_id);

        let activity = {
            let mut db =
                ikore_terminal::history::open(self.db_path()).map_err(|_| BranchSwitchError {
                    code: BranchSwitchErrorCode::IndexUnavailable,
                    message: "The Sky index is not ready.".to_owned(),
                })?;
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|_| BranchSwitchError {
                    code: BranchSwitchErrorCode::IndexUnavailable,
                    message: "The Sky index is not ready.".to_owned(),
                })?;
            let activity =
                project_execution_activity(&tx, project_id, self.transport()).map_err(|_| {
                    BranchSwitchError {
                        code: BranchSwitchErrorCode::IndexUnavailable,
                        message: "The Sky index is not ready.".to_owned(),
                    }
                })?;
            let owners =
                crate::git_tool::base::owners(&tx, project_id).map_err(|_| BranchSwitchError {
                    code: BranchSwitchErrorCode::IndexUnavailable,
                    message: "File ownership unavailable.".into(),
                })?;
            if !owners.is_empty() {
                return Err(BranchSwitchError {
                    code: BranchSwitchErrorCode::ExecutionHoldsFiles,
                    message: format!(
                        "Wait for these executions to release files before switching: {}",
                        owners.join(", ")
                    ),
                });
            }
            drop(tx);
            activity
        };

        let mut handle =
            open_sky_index(self.index_dir(), project_id).map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        let mut edits = self
            .human_edits_map()
            .get(&(
                project_id.to_owned(),
                preview.source_branch.clone(),
                preview.source_oid.clone(),
            ))
            .cloned()
            .unwrap_or_else(HumanEditStore::new);
        let pinned = self.transport().pinned_generations(project_id);
        let mut ctx =
            SkyGitHostContext::new(project_id, workspace_root, &mut handle, &mut edits, git);
        ctx.pinned_generations = &pinned;

        let result = execute_branch_switch_with(
            &mut ctx,
            preview,
            dirty_action,
            activity,
            watchers,
            || self.drain_paused_watcher_paths(project_id),
        )?;

        // 4-Q82 & 4f: emit `sky_events` BEFORE pruning retired generations.
        self.emit_generation_events(&handle, &result.generation)
            .map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        self.writer().flush();

        // 4-Q76 & E2: revoke tokens bound to the old branch on branch change; read-only steps
        // continue without Sky on their next refused tool call and are logged.
        if result.branch_changed {
            let revoked = self
                .transport()
                .revoke_branch_tokens(project_id, &preview.source_branch);
            if !revoked.is_empty() {
                eprintln!(
                    "Sky revoked {} read-only execution token(s) on project {} after switching from {} to {}; steps continue without Sky.",
                    revoked.len(),
                    project_id,
                    preview.source_branch,
                    result.outcome.target_branch,
                );
            }
        }

        // Recompute pinned generations after revocation and prune retired generations (`4-Q82`).
        let pinned_after = self.transport().pinned_generations(project_id);
        let _ =
            prune_retired_generations(&mut handle, &result.outcome.target_branch, 2, &pinned_after);

        let canonical_root = workspace_root
            .canonicalize()
            .unwrap_or_else(|_| workspace_root.to_path_buf());
        self.attach_synced_generation(project_id, canonical_root, handle, &result.generation)
            .map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        self.update_watched_head(
            project_id,
            &result.outcome.target_branch,
            &result.outcome.head_oid,
        );
        // 5-Q12 (4): carry over active human-edit incidents for unchanged Constellations when
        // dirty working-tree files were NOT discarded or stashed by the branch switch.
        if dirty_action.is_none() {
            let _ = self.migrate_human_edit_incidents_across_head(
                project_id,
                workspace_root,
                &preview.source_branch,
                &preview.source_oid,
                &result.outcome.target_branch,
                &result.outcome.head_oid,
                git,
            );
        }
        self.update_human_edit_watcher_head(
            project_id,
            workspace_root,
            &result.outcome.target_branch,
            &result.outcome.head_oid,
        );
        self.discard_pending_human_edit_events(project_id);

        Ok(result.outcome)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use ikore_contracts::custom_pipeline::{
        AgentSkyGrantV1, AgentSkySearchType, AgentStep, CustomPipelineDefinitionV1, PipelineStep,
        PipelineTrigger, StepAgent, StepOutput, StepTransport,
    };
    use ikore_sky::git_branch::{
        BranchSwitchErrorCode, DirtyWorktreeAction, EXECUTION_HOLDS_FILES_MESSAGE,
        GitCommandOutput, GitRunner, PULSATION_RUNNING_MESSAGE, SystemGit, WatcherControl,
    };
    use ikore_sky::observatory::{ConstellationId, compute_star_base};
    use ikore_sky::search::HostSearchContext;
    use ikore_sky::tools::{
        ExecutionId, ExecutorSkyPolicy, SkyCapability, StepRegistration, ToolErrorCode,
    };
    use rusqlite::params;

    use super::*;
    use crate::custom_pipelines::{SaveCustomPipelineOutcome, SaveCustomPipelineRequest};
    use crate::persistence_service::{
        CreateProjectRequest, CreatePulsationRequest, OpenProjectRequest, PersistenceService,
    };
    use crate::sky_host::app::{SkyApp, sky_app};
    use crate::sky_host::listener::StepBinding;

    struct RecordingWatchers {
        events: Vec<&'static str>,
    }

    impl RecordingWatchers {
        fn new() -> Self {
            Self { events: Vec::new() }
        }
    }

    impl WatcherControl for RecordingWatchers {
        fn pause_watchers(&mut self) {
            self.events.push("pause");
        }
        fn resume_watchers(&mut self) {
            self.events.push("resume");
        }
    }

    struct FailingSwitchGit;

    impl GitRunner for FailingSwitchGit {
        fn run(
            &self,
            cwd: &Path,
            args: &[&str],
            stdin: Option<&[u8]>,
            read_only: bool,
        ) -> Result<GitCommandOutput, BranchSwitchError> {
            if args.first() == Some(&"switch") {
                return Ok(GitCommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"error: simulated git switch failure\n".to_vec(),
                });
            }
            SystemGit.run(cwd, args, stdin, read_only)
        }
    }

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

    fn seed_git_sky_project() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        PersistenceService,
        String,
    ) {
        let data_dir = tempfile::tempdir().unwrap();
        let repo_dir = tempfile::tempdir().unwrap();
        git_ok(repo_dir.path(), &["init", "-b", "main"]);
        let callout = "\
> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0G · behavior
> Bill totals include the processing fee.
> coordinates: `src/bill.rs` · symbol: `crate::bill::compute_bill` · fp: `amount + fee`";
        let note = format!(
            "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0F
title: Billing charges
region: src
---
## Purpose

Calculates bills cleanly.

## Stars

{callout}
"
        );
        let base = compute_star_base(
            callout,
            &ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0F".to_owned()),
            "Stars",
        );
        write_file(
            repo_dir.path(),
            "observatory/sky.toml",
            "format_version = 1\n",
        );
        write_file(repo_dir.path(), "observatory/billing/charges.md", &note);
        write_file(
            repo_dir.path(),
            "observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0G.md",
            &format!(
                "live star_01JDXK3M9Q7Z4V8B2N6C5T1R0G con_01JDXK3M9Q7Z4V8B2N6C5T1R0F {} agent p1 p1\n",
                base.0
            ),
        );
        write_file(
            repo_dir.path(),
            "src/bill.rs",
            "pub fn compute_bill(amount: i64, fee: i64) -> i64 {\n    amount + fee\n}\n",
        );
        git_ok(repo_dir.path(), &["add", "."]);
        git_ok(repo_dir.path(), &["commit", "-m", "Init billing"]);

        git_ok(repo_dir.path(), &["checkout", "-b", "feat/orders"]);
        write_file(
            repo_dir.path(),
            "src/bill.rs",
            "pub fn compute_bill(amount: i64, fee: i64, extra: i64) -> i64 {\n    amount + fee + extra\n}\n",
        );
        git_ok(repo_dir.path(), &["add", "src/bill.rs"]);
        git_ok(repo_dir.path(), &["commit", "-m", "Update bill signature"]);
        git_ok(repo_dir.path(), &["checkout", "main"]);

        let service = PersistenceService::initialize(data_dir.path()).unwrap();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: repo_dir.path().to_string_lossy().into_owned(),
                name: Some("Sky Git Test".to_owned()),
            })
            .unwrap()
            .project;
        (data_dir, repo_dir, service, project.id)
    }

    #[test]
    fn durable_owner_blocks_switch_even_without_a_running_job() {
        let (_data, repo, service, project_id) = seed_git_sky_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();
        let writer = crate::mediated_writes::Actor::agent("held", "a", "Agent", "1");
        let receipt = service
            .read_for_write(&project_id, &writer, "held.rs")
            .unwrap();
        service
            .write_read_version(&project_id, &writer, &receipt, Some("saved"))
            .unwrap();
        let preview = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/orders")
            .unwrap();
        assert!(!preview.stash_allowed);
        let mut watchers = RecordingWatchers::new();
        let error = app
            .execute_branch_switch(&project_id, repo.path(), &preview, None, &mut watchers)
            .unwrap_err();
        assert_eq!(error.code, BranchSwitchErrorCode::ExecutionHoldsFiles);
        assert!(watchers.events.is_empty());
        assert_eq!(
            git_ok(repo.path(), &["branch", "--show-current"]).trim(),
            "main"
        );
        assert_eq!(
            fs::read_to_string(repo.path().join("held.rs")).unwrap(),
            "saved"
        );
    }

    #[test]
    fn writing_execution_blocks_switch_while_paused_execution_blocks_stash_and_read_only_loses_token()
     {
        let (_data, repo, service, project_id) = seed_git_sky_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();

        // 1. Running pulsation with an active writing stage job blocks switch with `pulsation_running`.
        let db = service.connection().unwrap();
        db.execute(
            "INSERT INTO pulsations(id, project_id, feature_name, stage, status, created_at, updated_at, pipeline_version)
             VALUES ('pulse-run', ?1, 'Billing', 'Code', 'running', '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z', 4)",
            [&project_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO jobs(id, pulsation_id, project_id, kind, status, attempts, input_revision, generation, state_version, job_class, idempotency_key, created_at, updated_at)
             VALUES ('job-run', 'pulse-run', ?1, 'run_stage::Code', 'running', 1, 1, 1, 1, 'main', 'idem-job-run', '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z')",
            [&project_id],
        )
        .unwrap();
        let err = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/orders")
            .expect_err("running writing stage job must block switch");
        assert_eq!(err.code, BranchSwitchErrorCode::PulsationRunning);
        assert_eq!(err.message, PULSATION_RUNNING_MESSAGE);

        // 2. Paused execution holding files (`checkpoint` + `interrupted` job) allows preview with
        // `stash_allowed = false`, and refuses `StashAndSwitch` with `execution_holds_files` without
        // creating any stash.
        db.execute(
            "UPDATE pulsations SET status = 'checkpoint' WHERE id = 'pulse-run'",
            [],
        )
        .unwrap();
        db.execute(
            "UPDATE jobs SET status = 'interrupted' WHERE id = 'job-run'",
            [],
        )
        .unwrap();
        write_file(
            repo.path(),
            "src/bill.rs",
            "pub fn compute_bill(amount: i64, fee: i64) -> i64 {\n    amount + fee + 99\n}\n",
        );
        let preview = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/orders")
            .expect("paused pulsation allows preview");
        assert!(preview.dirty_worktree);
        assert!(!preview.stash_allowed);
        let mut watchers = RecordingWatchers::new();
        let hold_err = app
            .execute_branch_switch(
                &project_id,
                repo.path(),
                &preview,
                Some(DirtyWorktreeAction::StashAndSwitch),
                &mut watchers,
            )
            .expect_err("paused execution holding files must reject StashAndSwitch");
        assert_eq!(hold_err.code, BranchSwitchErrorCode::ExecutionHoldsFiles);
        assert_eq!(hold_err.message, EXECUTION_HOLDS_FILES_MESSAGE);
        assert!(git_ok(repo.path(), &["stash", "list"]).is_empty());
        assert!(watchers.events.is_empty());

        // Restore clean checkout and mark pulsation and job done.
        git_ok(repo.path(), &["checkout", "--", "src/bill.rs"]);
        db.execute(
            "UPDATE pulsations SET status = 'done' WHERE id = 'pulse-run'",
            [],
        )
        .unwrap();
        db.execute("UPDATE jobs SET status = 'done' WHERE id = 'job-run'", [])
            .unwrap();

        // 3. Running read-only API-direct step + open Companion step do NOT block switch;
        // switch revokes their token on `main` (E2) without affecting another project on `main`.
        let ro_def = CustomPipelineDefinitionV1 {
            schema_version: 1,
            trigger: PipelineTrigger::Manual,
            steps: vec![PipelineStep::Agent(AgentStep {
                id: "ro-step".to_owned(),
                label: "Read only".to_owned(),
                agent: StepAgent {
                    transport: StepTransport::Api,
                    backend: None,
                    model: None,
                    model_profile: None,
                    thinking_level: "default".to_owned(),
                    api_route_id: Some("route-1".to_owned()),
                },
                instructions: "Inspect billing".to_owned(),
                output: StepOutput::Text,
                sky: Some(Box::new(AgentSkyGrantV1 {
                    search_types: vec![AgentSkySearchType::Project],
                    read_star: true,
                    ..Default::default()
                })),
            })],
        };
        let ro_json = serde_json::to_string(&ro_def).unwrap();
        db.execute(
            "INSERT INTO custom_pipelines(id, scope, project_id, name, description, current_version, archived, created_at, updated_at)
             VALUES ('pipe-ro', 'project', ?1, 'RO', 'Read only', 1, 0, '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z')",
            [&project_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO custom_pipeline_versions(pipeline_id, version, definition_json, definition_sha256, created_at)
             VALUES ('pipe-ro', 1, ?1, 'sha', '2026-12-05T00:00:00Z')",
            [&ro_json],
        )
        .unwrap();
        db.execute(
            "INSERT INTO custom_pipeline_runs(id, pipeline_id, version, project_id, trigger_kind, trigger_payload_json, resolved_definition_json, resolved_sha256, status, current_step, created_at, updated_at)
             VALUES ('run-ro', 'pipe-ro', 1, ?1, 'manual', '{}', ?2, 'sha', 'running', 0, '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z')",
            params![project_id, ro_json],
        )
        .unwrap();
        db.execute(
            "INSERT INTO custom_pipeline_step_runs(run_id, step_index, attempt, step_id, kind, status)
             VALUES ('run-ro', 0, 1, 'ro-step', 'agent', 'running')",
            [],
        )
        .unwrap();
        drop(db);

        let ro_exec = ExecutionId("companion:msg-1".to_owned());
        let ro_token = app
            .transport()
            .open_step(
                StepRegistration::own_project(ro_exec.clone(), &project_id, 5, 0),
                StepBinding {
                    context: HostSearchContext {
                        project_id: project_id.clone(),
                        branch_ref: "main".to_owned(),
                        head_oid: git_ok(repo.path(), &["rev-parse", "HEAD"]),
                        execution_id: ro_exec.0.clone(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "companion".to_owned(),
                        host_context_only: false,
                        capabilities: vec![SkyCapability::ReadStar],
                        query_limit: 5,
                        proposal_limit: 0,
                    },
                },
            )
            .unwrap();
        let other_exec = ExecutionId("companion:other-proj".to_owned());
        let other_token = app
            .transport()
            .open_step(
                StepRegistration::own_project(other_exec.clone(), "other-project", 5, 0),
                StepBinding {
                    context: HostSearchContext {
                        project_id: "other-project".to_owned(),
                        branch_ref: "main".to_owned(),
                        head_oid: "aaaa".to_owned(),
                        execution_id: other_exec.0.clone(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "companion".to_owned(),
                        host_context_only: false,
                        capabilities: vec![SkyCapability::ReadStar],
                        query_limit: 5,
                        proposal_limit: 0,
                    },
                },
            )
            .unwrap();

        let preview = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/orders")
            .expect("read-only steps must not block branch switch");
        assert_eq!(preview.distinct_changed_files, 1);
        assert_eq!(preview.distinct_affected_stars, 1);
        let outcome = app
            .execute_branch_switch(&project_id, repo.path(), &preview, None, &mut watchers)
            .expect("branch switch succeeds");
        assert_eq!(outcome.target_branch, "feat/orders");
        assert_eq!(watchers.events, vec!["pause", "resume"]);

        // Read-only token on switched project is revoked (E2), while other project's token stays valid.
        let refused = app
            .transport()
            .authorize_step_token(&ro_exec, &ro_token.plaintext_token)
            .expect_err("token bound to main must be revoked after switching to feat/orders");
        assert_eq!(refused.error.code, ToolErrorCode::InvalidExecution);
        assert!(
            app.transport()
                .authorize_step_token(&other_exec, &other_token.plaintext_token)
                .is_ok(),
            "switching one project must never revoke tokens of another project on main"
        );
    }

    #[test]
    fn branch_switch_emits_branch_switch_event_before_pruning_and_honors_live_vs_paused_pins() {
        let (_data, repo, service, project_id) = seed_git_sky_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();

        // Prepare a live step pinned to generation 1 on `feat/orders` after switching once,
        // and verify pausing drops the pin while an active step keeps its generation across pruning.
        let preview = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/orders")
            .unwrap();
        let mut watchers = RecordingWatchers::new();
        let out = app
            .execute_branch_switch(&project_id, repo.path(), &preview, None, &mut watchers)
            .unwrap();
        assert_eq!(out.target_branch, "feat/orders");
        assert_eq!(out.reanchored_stars, 1);
        assert_eq!(out.needs_repair_stars, 0);

        let pinned_seq = app
            .transport()
            .tools()
            .binding(&project_id)
            .unwrap()
            .generation()
            .seq;
        let live_exec = ExecutionId("pipeline:run-1:0".to_owned());
        let paused_exec = ExecutionId("pipeline:run-2:0".to_owned());
        app.transport()
            .pin_step_generation(&live_exec, &project_id, pinned_seq);
        app.transport()
            .pin_step_generation(&paused_exec, &project_id, pinned_seq + 99);
        assert_eq!(
            app.transport().pinned_generations(&project_id),
            vec![pinned_seq, pinned_seq + 99]
        );
        // Pausing drops the pin (`4-Q82`).
        app.transport().pause_step(&paused_exec);
        assert_eq!(
            app.transport().pinned_generations(&project_id),
            vec![pinned_seq]
        );

        // Advance `feat/orders` on disk so `star_...R0G` transitions from `verified` -> `stale`
        // across two switches on `feat/orders` and verify `sky_events` records `cause.kind == "branch_switch"`.
        let back = app
            .prepare_branch_switch(&project_id, repo.path(), "main")
            .unwrap();
        app.execute_branch_switch(&project_id, repo.path(), &back, None, &mut watchers)
            .unwrap();
        // Make `feat/orders` break `fp` on a branch where `main` had it verified, then switch to a new branch `feat/stale`.
        git_ok(repo.path(), &["checkout", "-b", "feat/stale"]);
        write_file(
            repo.path(),
            "src/bill.rs",
            "pub fn compute_bill(amount: i64, fee: i64) -> i64 {\n    amount * fee\n}\n",
        );
        git_ok(repo.path(), &["add", "src/bill.rs"]);
        git_ok(repo.path(), &["commit", "-m", "Break fp"]);
        git_ok(repo.path(), &["checkout", "main"]);
        // First publish a verified generation on `feat/stale` at main's commit, then move `feat/stale` forward.
        let stale_tip = git_ok(repo.path(), &["rev-parse", "feat/stale"]);
        let main_tip = git_ok(repo.path(), &["rev-parse", "main"]);
        git_ok(repo.path(), &["branch", "-f", "feat/stale", &main_tip]);
        let p1 = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/stale")
            .unwrap();
        app.execute_branch_switch(&project_id, repo.path(), &p1, None, &mut watchers)
            .unwrap();
        let p2 = app
            .prepare_branch_switch(&project_id, repo.path(), "main")
            .unwrap();
        app.execute_branch_switch(&project_id, repo.path(), &p2, None, &mut watchers)
            .unwrap();
        git_ok(repo.path(), &["branch", "-f", "feat/stale", &stale_tip]);
        let p3 = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/stale")
            .unwrap();
        app.execute_branch_switch(&project_id, repo.path(), &p3, None, &mut watchers)
            .unwrap();

        let db = service.connection().unwrap();
        let envelope_json: String = db
            .query_row(
                "SELECT envelope_json FROM sky_events
                 WHERE project_id = ?1 AND branch_ref = 'feat/stale' AND event = 'stars.stale'
                 ORDER BY generation_seq DESC LIMIT 1",
                [&project_id],
                |row| row.get(0),
            )
            .expect("stars.stale event emitted for branch_switch");
        assert!(
            envelope_json.contains("\"branch_switch\""),
            "expected cause kind branch_switch in {envelope_json}"
        );
    }

    #[test]
    fn failed_git_switch_resumes_watchers_keeps_origin_active_and_preserves_created_stash() {
        let (_data, repo, service, project_id) = seed_git_sky_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();
        let main_oid = git_ok(repo.path(), &["rev-parse", "HEAD"]);

        // Dirty worktree + clean recovery file check (`4-Q85`).
        write_file(
            repo.path(),
            "observatory/.sky/recovery/journal.tmp",
            "transient",
        );
        let clean_preview = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/orders")
            .unwrap();
        assert!(
            !clean_preview.dirty_worktree,
            "observatory/.sky/recovery/ must never mark the worktree dirty"
        );

        write_file(repo.path(), "src/untracked.rs", "pub fn u() {}\n");
        let dirty_preview = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/orders")
            .unwrap();
        assert!(dirty_preview.dirty_worktree);
        assert!(dirty_preview.stash_allowed);

        let mut watchers = RecordingWatchers::new();
        let err = app
            .execute_branch_switch_with_runner(
                &project_id,
                repo.path(),
                &dirty_preview,
                Some(DirtyWorktreeAction::StashAndSwitch),
                &mut watchers,
                &FailingSwitchGit,
            )
            .expect_err("failing git switch must return SwitchFailed");
        assert_eq!(err.code, BranchSwitchErrorCode::SwitchFailed);
        assert_eq!(
            watchers.events,
            vec!["pause", "resume"],
            "watchers must resume even when git switch fails"
        );
        assert_eq!(
            git_ok(repo.path(), &["rev-parse", "--abbrev-ref", "HEAD"]),
            "main"
        );
        assert_eq!(git_ok(repo.path(), &["rev-parse", "HEAD"]), main_oid);
        let stash_list = git_ok(repo.path(), &["stash", "list"]);
        assert!(
            stash_list.contains("Ikore: switch to feat/orders"),
            "stash created before failed switch must remain accessible: {stash_list}"
        );
        // Origin binding stays active on `main`.
        let binding = app.transport().tools().binding(&project_id).unwrap();
        assert_eq!(binding.generation().branch_ref, "main");
        assert_eq!(binding.generation().head_oid, main_oid);
    }

    #[test]
    fn remote_branch_selection_tracks_remote_or_reuses_existing_local_branch() {
        let (_data, repo, service, project_id) = seed_git_sky_project();
        let remote_dir = tempfile::tempdir().unwrap();
        git_ok(remote_dir.path(), &["init", "--bare"]);
        git_ok(
            repo.path(),
            &[
                "remote",
                "add",
                "origin",
                remote_dir.path().to_str().unwrap(),
            ],
        );
        git_ok(repo.path(), &["push", "-u", "origin", "main"]);
        git_ok(repo.path(), &["push", "origin", "feat/orders"]);
        // Delete local `feat/orders` so only `origin/feat/orders` exists.
        git_ok(repo.path(), &["branch", "-D", "feat/orders"]);

        let app = SkyApp::new_with(service.database_path(), None, false);
        let inventory = app.list_branches(repo.path()).unwrap();
        assert!(inventory.local_branches.contains(&"main".to_owned()));
        assert!(!inventory.local_branches.contains(&"feat/orders".to_owned()));
        assert!(
            inventory
                .remote_branches
                .contains(&"origin/feat/orders".to_owned())
        );

        let preview = app
            .prepare_branch_switch(&project_id, repo.path(), "origin/feat/orders")
            .unwrap();
        let mut watchers = RecordingWatchers::new();
        let outcome = app
            .execute_branch_switch(&project_id, repo.path(), &preview, None, &mut watchers)
            .unwrap();
        assert_eq!(outcome.target_branch, "feat/orders");
        assert_eq!(
            git_ok(repo.path(), &["rev-parse", "--abbrev-ref", "HEAD"]),
            "feat/orders"
        );
        assert_eq!(
            git_ok(
                repo.path(),
                &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]
            ),
            "origin/feat/orders"
        );

        // Switch back to `main`, then select `origin/feat/orders` again: reuses existing local branch.
        let back = app
            .prepare_branch_switch(&project_id, repo.path(), "main")
            .unwrap();
        app.execute_branch_switch(&project_id, repo.path(), &back, None, &mut watchers)
            .unwrap();
        let again = app
            .prepare_branch_switch(&project_id, repo.path(), "origin/feat/orders")
            .unwrap();
        let outcome2 = app
            .execute_branch_switch(&project_id, repo.path(), &again, None, &mut watchers)
            .unwrap();
        assert_eq!(outcome2.target_branch, "feat/orders");
    }

    #[test]
    fn activity_classification_exhaustively_covers_every_enum_variant() {
        let pulsations = [
            (PulsationStatus::Idle, ExecutionActivityClass::Inactive),
            (
                PulsationStatus::Planning,
                ExecutionActivityClass::HoldsFiles,
            ),
            (PulsationStatus::Running, ExecutionActivityClass::HoldsFiles),
            (
                PulsationStatus::Checkpoint,
                ExecutionActivityClass::HoldsFiles,
            ),
            (PulsationStatus::Done, ExecutionActivityClass::Inactive),
            (PulsationStatus::Failed, ExecutionActivityClass::Inactive),
        ];
        for (status, expected) in pulsations {
            assert_eq!(
                PulsationStatus::from_db_value(status.as_db_value()),
                Some(status)
            );
            assert_eq!(classify_pulsation_status(status), expected, "{status:?}");
        }

        let jobs = [
            (
                JobStatus::Pending,
                ExecutionActivityClass::Inactive,
                ExecutionActivityClass::Inactive,
            ),
            (
                JobStatus::Running,
                ExecutionActivityClass::WritingRunning,
                ExecutionActivityClass::ReadOnlyRunning,
            ),
            (
                JobStatus::Done,
                ExecutionActivityClass::Inactive,
                ExecutionActivityClass::Inactive,
            ),
            (
                JobStatus::Failed,
                ExecutionActivityClass::Inactive,
                ExecutionActivityClass::Inactive,
            ),
            (
                JobStatus::Interrupted,
                ExecutionActivityClass::HoldsFiles,
                ExecutionActivityClass::HoldsFiles,
            ),
        ];
        for (status, when_writing, when_read_only) in jobs {
            assert_eq!(JobStatus::from_db_value(status.as_db_value()), Some(status));
            assert_eq!(
                classify_job_status(status, true),
                when_writing,
                "{status:?} writing"
            );
            assert_eq!(
                classify_job_status(status, false),
                when_read_only,
                "{status:?} read-only"
            );
        }

        let pipeline_runs = [
            (PipelineRunStatus::Queued, ExecutionActivityClass::Inactive),
            (PipelineRunStatus::Running, ExecutionActivityClass::Inactive),
            (
                PipelineRunStatus::WaitingGate,
                ExecutionActivityClass::HoldsFiles,
            ),
            (PipelineRunStatus::Done, ExecutionActivityClass::Inactive),
            (PipelineRunStatus::Failed, ExecutionActivityClass::Inactive),
            (
                PipelineRunStatus::Cancelled,
                ExecutionActivityClass::Inactive,
            ),
            (
                PipelineRunStatus::Interrupted,
                ExecutionActivityClass::HoldsFiles,
            ),
        ];
        for (status, expected) in pipeline_runs {
            assert_eq!(PipelineRunStatus::parse(status.as_str()), Some(status));
            assert_eq!(classify_pipeline_run_status(status), expected, "{status:?}");
        }

        let step_runs = [
            (
                StepRunStatus::Queued,
                ExecutionActivityClass::Inactive,
                ExecutionActivityClass::Inactive,
            ),
            (
                StepRunStatus::Running,
                ExecutionActivityClass::WritingRunning,
                ExecutionActivityClass::ReadOnlyRunning,
            ),
            (
                StepRunStatus::WaitingGate,
                ExecutionActivityClass::HoldsFiles,
                ExecutionActivityClass::HoldsFiles,
            ),
            (
                StepRunStatus::Passed,
                ExecutionActivityClass::Inactive,
                ExecutionActivityClass::Inactive,
            ),
            (
                StepRunStatus::Rejected,
                ExecutionActivityClass::Inactive,
                ExecutionActivityClass::Inactive,
            ),
            (
                StepRunStatus::Done,
                ExecutionActivityClass::Inactive,
                ExecutionActivityClass::Inactive,
            ),
            (
                StepRunStatus::Failed,
                ExecutionActivityClass::Inactive,
                ExecutionActivityClass::Inactive,
            ),
            (
                StepRunStatus::Cancelled,
                ExecutionActivityClass::Inactive,
                ExecutionActivityClass::Inactive,
            ),
            (
                StepRunStatus::Interrupted,
                ExecutionActivityClass::HoldsFiles,
                ExecutionActivityClass::HoldsFiles,
            ),
        ];
        for (status, when_writing, when_read_only) in step_runs {
            assert_eq!(StepRunStatus::parse(status.as_str()), Some(status));
            assert_eq!(
                classify_step_run_status(status, true),
                when_writing,
                "{status:?} writing"
            );
            assert_eq!(
                classify_step_run_status(status, false),
                when_read_only,
                "{status:?} read-only"
            );
        }
    }

    #[test]
    fn project_execution_activity_reflects_jobs_checkpoints_and_resumed_pipeline_attempts() {
        let (_data, _repo, service, project_id) = seed_git_sky_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let db = service.connection().unwrap();

        // Empty project: clean activity, stash allowed.
        let idle = project_execution_activity(&db, &project_id, app.transport()).unwrap();
        assert!(!idle.blocks_switch());
        assert!(idle.stash_allowed());

        // Read-only background job (`prepare_context`) never blocks switching or stashing.
        db.execute(
            "INSERT INTO pulsations(id, project_id, feature_name, stage, status, created_at, updated_at, pipeline_version)
             VALUES ('p-idle', ?1, 'Prep', 'Intake', 'idle', '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z', 4)",
            [&project_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO jobs(id, pulsation_id, project_id, kind, status, attempts, input_revision, generation, state_version, job_class, idempotency_key, created_at, updated_at)
             VALUES ('job-prep', 'p-idle', ?1, 'prepare_context', 'running', 1, 1, 1, 1, 'background', 'idem-prep', '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z')",
            [&project_id],
        )
        .unwrap();
        let prep = project_execution_activity(&db, &project_id, app.transport()).unwrap();
        assert_eq!(prep.writing_running, 0);
        assert_eq!(prep.paused_holding_files, 0);
        assert_eq!(prep.read_only_running, 1);
        assert!(prep.stash_allowed());

        // Interrupted job holds files even while pulsation is idle.
        db.execute(
            "UPDATE jobs SET kind = 'run_stage::Code', status = 'interrupted' WHERE id = 'job-prep'",
            [],
        )
        .unwrap();
        let interrupted_job =
            project_execution_activity(&db, &project_id, app.transport()).unwrap();
        assert!(!interrupted_job.blocks_switch());
        assert!(!interrupted_job.stash_allowed());
        db.execute("UPDATE jobs SET status = 'done' WHERE id = 'job-prep'", [])
            .unwrap();

        // Custom pipeline run interrupted on attempt 1, then resumed and finished on attempt 2:
        // once attempt 2 completes, the historical interrupted attempt 1 no longer holds files.
        let write_def = CustomPipelineDefinitionV1 {
            schema_version: 1,
            trigger: PipelineTrigger::Manual,
            steps: vec![PipelineStep::Agent(AgentStep {
                id: "writer".to_owned(),
                label: "Writer".to_owned(),
                agent: StepAgent {
                    transport: StepTransport::Cli,
                    backend: Some("claude".to_owned()),
                    model: None,
                    model_profile: None,
                    thinking_level: "default".to_owned(),
                    api_route_id: None,
                },
                instructions: "Edit".to_owned(),
                output: StepOutput::Text,
                sky: None,
            })],
        };
        let def_json = serde_json::to_string(&write_def).unwrap();
        db.execute(
            "INSERT INTO custom_pipelines(id, scope, project_id, name, description, current_version, archived, created_at, updated_at)
             VALUES ('pipe-hist', 'project', ?1, 'Hist', '', 1, 0, '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z')",
            [&project_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO custom_pipeline_versions(pipeline_id, version, definition_json, definition_sha256, created_at)
             VALUES ('pipe-hist', 1, ?1, 'sha', '2026-12-05T00:00:00Z')",
            [&def_json],
        )
        .unwrap();
        db.execute(
            "INSERT INTO custom_pipeline_runs(id, pipeline_id, version, project_id, trigger_kind, trigger_payload_json, resolved_definition_json, resolved_sha256, status, current_step, created_at, updated_at)
             VALUES ('run-hist', 'pipe-hist', 1, ?1, 'manual', '{}', ?2, 'sha', 'interrupted', 0, '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z')",
            params![project_id, def_json],
        )
        .unwrap();
        db.execute(
            "INSERT INTO custom_pipeline_step_runs(run_id, step_index, attempt, step_id, kind, status)
             VALUES ('run-hist', 0, 1, 'writer', 'agent', 'interrupted')",
            [],
        )
        .unwrap();
        let while_interrupted =
            project_execution_activity(&db, &project_id, app.transport()).unwrap();
        assert!(!while_interrupted.blocks_switch());
        assert!(!while_interrupted.stash_allowed());

        db.execute(
            "UPDATE custom_pipeline_runs SET status = 'done' WHERE id = 'run-hist'",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO custom_pipeline_step_runs(run_id, step_index, attempt, step_id, kind, status)
             VALUES ('run-hist', 0, 2, 'writer', 'agent', 'done')",
            [],
        )
        .unwrap();
        let after_resume_done =
            project_execution_activity(&db, &project_id, app.transport()).unwrap();
        assert!(!after_resume_done.blocks_switch());
        assert!(after_resume_done.stash_allowed());
    }

    struct BlockingSwitchGit {
        entered_tx: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
        release_rx: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    }

    impl GitRunner for BlockingSwitchGit {
        fn run(
            &self,
            cwd: &Path,
            args: &[&str],
            stdin: Option<&[u8]>,
            read_only: bool,
        ) -> Result<GitCommandOutput, BranchSwitchError> {
            if args.first() == Some(&"switch") {
                if let Some(tx) = self.entered_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = self.release_rx.lock().unwrap().take() {
                    let _ = rx.recv_timeout(std::time::Duration::from_secs(15));
                }
            }
            SystemGit.run(cwd, args, stdin, read_only)
        }
    }

    #[test]
    fn branch_switch_blocks_new_writing_claims_until_switch_finishes_and_wakes_scheduler() {
        use std::sync::{Arc, Mutex, mpsc};
        use std::time::Duration;

        let (_data, repo_a, service, project_a) = seed_git_sky_project();
        service
            .open_project(OpenProjectRequest {
                project_id: project_a.clone(),
            })
            .unwrap();
        let app = sky_app(service.database_path());
        assert!(
            app.wait_for_project_indexing(&project_a, Duration::from_secs(20)),
            "project index must finish rebuilding before preparing the switch"
        );

        let preview = app
            .prepare_branch_switch(&project_a, repo_a.path(), "feat/orders")
            .unwrap();

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let blocking_git = Arc::new(BlockingSwitchGit {
            entered_tx: Mutex::new(Some(entered_tx)),
            release_rx: Mutex::new(Some(release_rx)),
        });

        let switch_app = Arc::clone(&app);
        let switch_project = project_a.clone();
        let switch_root = repo_a.path().to_path_buf();
        let switch_preview = preview.clone();
        let switch_git = Arc::clone(&blocking_git);
        let switch_thread = std::thread::spawn(move || {
            let mut watchers = RecordingWatchers::new();
            switch_app.execute_branch_switch_with_runner(
                &switch_project,
                &switch_root,
                &switch_preview,
                None,
                &mut watchers,
                switch_git.as_ref(),
            )
        });

        // Wait until the switch thread is blocked right inside `git switch`.
        entered_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("branch switch must enter blocking git switch");
        assert!(app.is_branch_switch_active(&project_a));

        // Queue a pulsation stage job AND a writing custom pipeline step on the switching project.
        let pulse_a = service
            .create_pulsation(CreatePulsationRequest {
                project_id: project_a.clone(),
                feature_name: "Queued During Switch".to_owned(),
            })
            .unwrap()
            .pulsation;
        let writing_pipeline = match service
            .save_custom_pipeline(SaveCustomPipelineRequest {
                project_id: project_a.clone(),
                pipeline_id: None,
                expected_version: None,
                scope: None,
                parent_pipeline_id: None,
                name: "Queued Writer During Switch".to_owned(),
                description: String::new(),
                definition: CustomPipelineDefinitionV1 {
                    schema_version: 1,
                    trigger: PipelineTrigger::Manual,
                    steps: vec![PipelineStep::Agent(AgentStep {
                        id: "writer-step".to_owned(),
                        label: "Writer".to_owned(),
                        agent: StepAgent {
                            transport: StepTransport::Cli,
                            backend: Some("claude".to_owned()),
                            model: Some("haiku".to_owned()),
                            model_profile: None,
                            thinking_level: "default".to_owned(),
                            api_route_id: None,
                        },
                        instructions: "Edit files.".to_owned(),
                        output: StepOutput::Text,
                        sky: None,
                    })],
                },
            })
            .unwrap()
        {
            SaveCustomPipelineOutcome::Saved { pipeline } => *pipeline,
            SaveCustomPipelineOutcome::Invalid { errors } => panic!("{errors:?}"),
        };
        let run_a = service
            .start_custom_pipeline_run(&project_a, &writing_pipeline.id)
            .unwrap();

        // While blocked inside `git switch`, NEITHER engine claims Project A's writing work.
        assert!(
            service.claim_next_pending_job().unwrap().is_none(),
            "pulsation scheduler must not claim writing jobs on a switching project"
        );
        assert!(
            service.claim_next_automation_step().unwrap().is_none(),
            "custom pipeline engine must not claim writing steps on a switching project"
        );

        // Another project B is NOT starved while Project A is switching.
        let repo_b = tempfile::tempdir().unwrap();
        let project_b = service
            .create_project(CreateProjectRequest {
                workspace_path: repo_b.path().to_string_lossy().into_owned(),
                name: Some("Other Project".to_owned()),
            })
            .unwrap()
            .project
            .id;
        let pulse_b = service
            .create_pulsation(CreatePulsationRequest {
                project_id: project_b.clone(),
                feature_name: "Independent Project".to_owned(),
            })
            .unwrap()
            .pulsation;
        let (claimed_b, _) = service
            .claim_next_pending_job()
            .unwrap()
            .expect("other project's pulsation job must not be starved");
        assert_eq!(claimed_b.pulsation_id.as_deref(), Some(pulse_b.id.as_str()));
        // Free Project B's main slot so Project A can be claimed once its switch ends.
        service
            .release_runtime_slot(&format!("{}:{}", claimed_b.id, claimed_b.attempts))
            .unwrap();

        // Arm a wakeup listener before releasing the blocked `git switch`.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let notified = service.scheduler_wakeup().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            release_tx.send(()).unwrap();
            let outcome = switch_thread
                .join()
                .expect("switch thread must not panic")
                .expect("branch switch must succeed once released");
            assert_eq!(outcome.target_branch, "feat/orders");
            assert!(!app.is_branch_switch_active(&project_a));

            tokio::time::timeout(Duration::from_secs(5), notified)
                .await
                .expect("completing branch switch must wake the schedulers");
        });

        // Once the switch finishes, BOTH queued executions on Project A are immediately claimable.
        let (claimed_a, _) = service
            .claim_next_pending_job()
            .unwrap()
            .expect("queued pulsation job must be claimed after switch ends");
        assert_eq!(claimed_a.pulsation_id.as_deref(), Some(pulse_a.id.as_str()));
        let claimed_step = service
            .claim_next_automation_step()
            .unwrap()
            .expect("queued writing pipeline step must be claimed after switch ends");
        assert_eq!(claimed_step.run_id, run_a);
        assert!(crate::sky_host::app::shutdown_sky_app(
            service.database_path()
        ));
    }

    #[test]
    fn shared_git_runner_resolves_once_per_sky_app_and_reuses_instance() {
        let (_data, repo, service, project_id) = seed_git_sky_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();

        let first = app.shared_git_runner().expect("first shared git runner");
        let second = app.shared_git_runner().expect("second shared git runner");
        assert!(
            std::ptr::eq(first, second),
            "SkyApp must reuse a single resolved CoreGitRunner instance"
        );
        let first_path = first.resolved_binary().path.clone();

        let branches = app.list_branches(repo.path()).unwrap();
        assert!(branches.local_branches.contains(&"main".to_owned()));
        let _preview = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/orders")
            .unwrap();
        app.ensure_head_consistent_for_step(&project_id, repo.path())
            .unwrap();

        let after = app.shared_git_runner().expect("reused git runner");
        assert!(std::ptr::eq(first, after));
        assert_eq!(after.resolved_binary().path, first_path);
    }
}
