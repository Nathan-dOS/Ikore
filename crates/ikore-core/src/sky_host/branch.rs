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

use crate::persistence_service::PersistenceServiceError;

use super::app::SkyApp;
use super::git_runner::CoreGitRunner;
use super::listener::SkyTransportHost;

/// Computes [`CheckoutExecutionActivity`] for `project_id` from durable `ikore.db` rows
/// and live `SkyTransportHost` steps (`FD6`, `4-Q76`).
///
/// - **Writing running** (blocks switch): any `pulsations` row with `status = 'running'`, or any
///   running custom pipeline step that can write to the checkout (CLI `agent`, `agent` with Sky
///   write grants, `host_tool` command/git step, or canonical role with repository access).
/// - **Paused holding files** (clears `stash_allowed`, rejects `StashAndSwitch` with
///   `execution_holds_files`): any pulsation parked in `checkpoint`, `paused`, `waiting_quota`,
///   `waiting_clarification`, or `interrupted`, or any custom pipeline run in `waiting_gate` or
///   `interrupted`.
/// - **Read-only running** (does not block; E2 revokes token on branch switch): Companion steps
///   and running read-only API/no-repo pipeline steps.
pub fn project_execution_activity(
    db: &Connection,
    project_id: &str,
    transport: &SkyTransportHost,
) -> Result<CheckoutExecutionActivity, PersistenceServiceError> {
    let running_pulsations: usize = db.query_row(
        "SELECT COUNT(*) FROM pulsations WHERE project_id = ?1 AND status = 'running'",
        [project_id],
        |row| row.get::<_, i64>(0),
    )? as usize;

    let paused_pulsations: usize = db.query_row(
        "SELECT COUNT(*) FROM pulsations
         WHERE project_id = ?1
           AND status IN ('checkpoint', 'paused', 'waiting_quota', 'waiting_clarification', 'interrupted')",
        [project_id],
        |row| row.get::<_, i64>(0),
    )? as usize;

    let paused_pipelines: usize = db.query_row(
        "SELECT COUNT(*) FROM custom_pipeline_runs
         WHERE project_id = ?1 AND status IN ('waiting_gate', 'interrupted')",
        [project_id],
        |row| row.get::<_, i64>(0),
    )? as usize;

    let mut writing_steps = 0usize;
    let mut read_only_steps = 0usize;
    {
        let mut stmt = db.prepare(
            "SELECT s.kind, s.step_id, r.resolved_definition_json
             FROM custom_pipeline_step_runs s
             JOIN custom_pipeline_runs r ON r.id = s.run_id
             WHERE r.project_id = ?1 AND r.status = 'running' AND s.status = 'running'",
        )?;
        let rows = stmt.query_map([project_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (kind, step_id, def_json) = row?;
            if step_writes_checkout(&kind, &step_id, &def_json) {
                writing_steps += 1;
            } else {
                read_only_steps += 1;
            }
        }
    }

    let transport_read_only = transport.active_read_only_steps(project_id);

    Ok(CheckoutExecutionActivity {
        writing_running: running_pulsations + writing_steps,
        paused_holding_files: paused_pulsations + paused_pipelines,
        read_only_running: read_only_steps + transport_read_only,
    })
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
    /// Lists local and remote branches for `workspace_root` using `CoreGitRunner` (`BS-R01`, `4-Q78`).
    pub fn list_branches(
        &self,
        workspace_root: &Path,
    ) -> Result<BranchInventory, BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        list_branches_grouped_with(&git, workspace_root)
    }

    /// Validates a new branch name against Git ref rules and collisions (`BS-R01`, `4-Q86`).
    pub fn validate_new_branch_name(
        &self,
        workspace_root: &Path,
        name: &str,
        existing_branches: &[String],
    ) -> Result<(), BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        validate_new_branch_name_with(&git, workspace_root, name, existing_branches)
    }

    /// Prepares a branch switch preview for `project_id`, computing [`CheckoutExecutionActivity`]
    /// from `ikore.db` and `SkyTransportHost` (`BS-R02`, `4-Q76`, `4-Q85`).
    pub fn prepare_branch_switch(
        &self,
        project_id: &str,
        workspace_root: &Path,
        target_branch: &str,
    ) -> Result<BranchSwitchPreview, BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        self.prepare_branch_switch_with_runner(project_id, workspace_root, target_branch, &git)
    }

    /// Variant accepting an explicit [`GitRunner`] (used by tests to inject failures or doubles).
    pub fn prepare_branch_switch_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        target_branch: &str,
        git: &dyn GitRunner,
    ) -> Result<BranchSwitchPreview, BranchSwitchError> {
        let db = Connection::open(self.db_path()).map_err(|_| BranchSwitchError {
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

    /// Executes a confirmed branch switch under the exclusive project guard (`BS-R03`–`BS-R05`, `4-Q76`, `4-Q82`).
    pub fn execute_branch_switch(
        &self,
        project_id: &str,
        workspace_root: &Path,
        preview: &BranchSwitchPreview,
        dirty_action: Option<DirtyWorktreeAction>,
        watchers: &mut dyn WatcherControl,
    ) -> Result<BranchSwitchOutcome, BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        self.execute_branch_switch_with_runner(
            project_id,
            workspace_root,
            preview,
            dirty_action,
            watchers,
            &git,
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

        let db = Connection::open(self.db_path()).map_err(|_| BranchSwitchError {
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
        drop(db);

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
    use crate::persistence_service::{CreateProjectRequest, PersistenceService};
    use crate::sky_host::app::SkyApp;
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
    fn writing_execution_blocks_switch_while_paused_execution_blocks_stash_and_read_only_loses_token()
     {
        let (_data, repo, service, project_id) = seed_git_sky_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();

        // 1. Running pulsation (writing) blocks switch with `pulsation_running`.
        let db = service.connection().unwrap();
        db.execute(
            "INSERT INTO pulsations(id, project_id, feature_name, stage, status, created_at, updated_at, pipeline_version)
             VALUES ('pulse-run', ?1, 'Billing', 'Code', 'running', '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z', 4)",
            [&project_id],
        )
        .unwrap();
        let err = app
            .prepare_branch_switch(&project_id, repo.path(), "feat/orders")
            .expect_err("running pulsation must block switch");
        assert_eq!(err.code, BranchSwitchErrorCode::PulsationRunning);
        assert_eq!(err.message, PULSATION_RUNNING_MESSAGE);

        // 2. Paused execution holding files (`checkpoint`) allows preview with `stash_allowed = false`,
        // and refuses `StashAndSwitch` with `execution_holds_files` without creating any stash.
        db.execute(
            "UPDATE pulsations SET status = 'checkpoint' WHERE id = 'pulse-run'",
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

        // Restore clean checkout and mark pulsation done.
        git_ok(repo.path(), &["checkout", "--", "src/bill.rs"]);
        db.execute(
            "UPDATE pulsations SET status = 'done' WHERE id = 'pulse-run'",
            [],
        )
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
}
