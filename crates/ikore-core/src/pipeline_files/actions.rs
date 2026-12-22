//! Action nodes the host runs between agents (`N46`, `N126`, `N127`; `I46`, `I47`). A module of
//! `persistence_service`.
//!
//! An action node holds no CLI slot. Its run row is a node of the execution like an agent's, with
//! the action as its JSON, so no CLI claim ever takes it:
//!
//! - `commit` commits the files the execution holds. It builds the commit on a private index, so
//!   what the developer staged stays staged, and runs the repository's hooks on it first. A hook
//!   that fails is never skipped and nothing is committed: the agent before the node gets a
//!   correction round that says so (`N126`, `OF7`). The committed files go back to the project.
//! - `pull_request` pushes the branch and opens a pull request with `gh`.
//! - `wait_checks` polls the checks of that pull request every 60 s, up to 120 s while nothing
//!   changes and up to 15 min while reading them fails; at the rate limit it keeps the last state
//!   with a short warning (`N127`).

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use ikore_contracts::app_actions::{
    CommitActionOutputV1, CommitFailureReason, PullRequestOutputV1,
};
use ikore_contracts::pipeline_file::{
    ActionNodeKind, ActionNodeV1, AgentBlockV1, DEFAULT_WAIT_CHECKS_MINUTES, PipelineFileV1,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::pipeline_engine::{
    execution_status, json, latest_nodes, now_text, settle_execution, stop_execution_in,
};
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::git_tool::process::{
    COMMIT_TIMEOUT_SECS, CommandOutput, HostBinary, ResolvedHostBinary, resolve_host_binary,
    run_host_command_with_input_and_env,
};
use crate::pipeline_files::execution::{ExecutionStatus, NodeStatus};
use crate::pipeline_files::graph::PipelineGraph;
use crate::secret_redactor::SecretRedactor;

/// First polling interval of a "wait for checks" node, and the one after a change (`I47`).
pub const CHECKS_POLL_SECS: u32 = 60;
/// Longest interval while nothing changes (`I47`).
pub const CHECKS_QUIET_MAX_SECS: u32 = 120;
/// Longest interval while reading the checks fails (`I47`).
pub const CHECKS_FAILING_MAX_SECS: u32 = 900;
/// Polls that found no check at all before the pull request counts as having none (`F28-Q67`).
pub const EMPTY_POLLS_BEFORE_NO_CHECKS: u32 = 3;
/// What a correction round after a failed hook tells the agent (`N126`, `OF7`).
pub const HOOK_CORRECTION: &str = "The repository's commit hook failed. Fix what it reports. Do not skip the hook and do not commit.";

/// How one read of the checks went, for the next interval (`I47`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollOutcome {
    Changed,
    Unchanged,
    /// Reading failed, or GitHub's rate limit answered.
    Failed,
}

/// The interval before the next read (`I47`): 60 s after a change; doubling up to 120 s while
/// nothing changes; doubling from 60 s up to 15 min while reading fails.
pub fn next_poll_secs(previous: u32, outcome: PollOutcome) -> u32 {
    let base = previous.max(CHECKS_POLL_SECS);
    match outcome {
        PollOutcome::Changed => CHECKS_POLL_SECS,
        PollOutcome::Unchanged => base.saturating_mul(2).min(CHECKS_QUIET_MAX_SECS),
        PollOutcome::Failed => base.saturating_mul(2).min(CHECKS_FAILING_MAX_SECS),
    }
}

/// One check of a pull request, as `gh pr checks --json name,bucket` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckState {
    pub name: String,
    /// `pass`, `fail`, `pending`, `skipping` or `cancel`.
    pub bucket: String,
}

/// Where a set of checks stands (`I47`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChecksVerdict {
    Pending { done: usize, total: usize },
    Failed { names: Vec<String> },
    Passed { total: usize },
}

/// The set is pending while any check has not finished; otherwise it failed if any check failed
/// or was cancelled; otherwise it passed (`I47`).
pub fn checks_verdict(checks: &[CheckState]) -> ChecksVerdict {
    let done = checks
        .iter()
        .filter(|check| check.bucket != "pending")
        .count();
    if done < checks.len() {
        return ChecksVerdict::Pending {
            done,
            total: checks.len(),
        };
    }
    let names: Vec<String> = checks
        .iter()
        .filter(|check| matches!(check.bucket.as_str(), "fail" | "cancel"))
        .map(|check| check.name.clone())
        .collect();
    if names.is_empty() {
        ChecksVerdict::Passed {
            total: checks.len(),
        }
    } else {
        ChecksVerdict::Failed { names }
    }
}

/// An action node the lane runs now.
#[derive(Debug, Clone)]
pub(crate) struct ActionClaim {
    pub(crate) node_run_id: String,
    pub(crate) execution_id: String,
    pub(crate) project_id: String,
    pub(crate) action: ActionNodeV1,
    pub(crate) file: PipelineFileV1,
    /// The branch the execution runs on, when it recorded one.
    pub(crate) branch: Option<String>,
    /// What the nodes before it handed to it, in the order they finished.
    pub(crate) inputs: Vec<String>,
}

/// How an action node ended this time.
enum ActionOutcome {
    /// Done: the text is its output, handed to the nodes after it.
    Done(String),
    /// Failed: the execution stops with this error.
    Failed(String),
    /// A hook refused the commit: the agent before the node gets a correction round.
    HookFailed(String),
    /// A wait for checks goes on; the node stays running until its next read.
    Waiting,
}

fn action_of(json: &str) -> Option<ActionNodeV1> {
    serde_json::from_str(json).ok()
}

const fn kind_db(kind: ActionNodeKind) -> &'static str {
    match kind {
        ActionNodeKind::Commit => "commit",
        ActionNodeKind::PullRequest => "pull_request",
        ActionNodeKind::WaitChecks => "wait_checks",
    }
}

fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// Runs git or gh in the project, with the host's process rules.
struct Tool {
    bin: ResolvedHostBinary,
    root: PathBuf,
    redactor: SecretRedactor,
}

impl Tool {
    fn new(binary: HostBinary, root: &Path) -> Result<Self, String> {
        Ok(Self {
            bin: resolve_host_binary(binary).map_err(|error| error.to_string())?,
            root: root.to_path_buf(),
            redactor: SecretRedactor::new().map_err(|error| error.to_string())?,
        })
    }

    async fn run(&self, args: &[&str], env: &[(&str, &OsStr)]) -> Result<CommandOutput, String> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        run_host_command_with_input_and_env(
            &self.bin,
            &self.root,
            &args,
            false,
            COMMIT_TIMEOUT_SECS,
            None,
            env,
            &self.redactor,
        )
        .await
        .map_err(|error| error.to_string())
    }

    /// The command's trimmed output, or its error output when it fails.
    async fn text(&self, args: &[&str], env: &[(&str, &OsStr)]) -> Result<String, String> {
        let output = self.run(args, env).await?;
        if output.success {
            Ok(output.stdout.trim().to_owned())
        } else {
            Err(format!(
                "`{} {}` failed: {}",
                self.bin.path.display(),
                args.first().copied().unwrap_or_default(),
                output_text(&output)
            ))
        }
    }
}

fn output_text(output: &CommandOutput) -> String {
    let both = format!("{}\n{}", output.stdout.trim(), output.stderr.trim());
    both.trim().to_owned()
}

impl PersistenceService {
    /// Takes the next action node that can run now: a waiting node whose predecessors delivered,
    /// or a running "wait for checks" whose next read is due. Never takes a CLI slot.
    pub(crate) fn claim_next_action_node(&self) -> Result<Option<ActionClaim>, Error> {
        // Most turns of the lane have no action node at all: a read answers that without
        // taking the write lock the pulsation's workers need.
        let any: bool = self.connection()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_executions
                WHERE status='running' AND pause_requested=0
                  AND instr(definition_json, '\"actions\"') > 0)",
            [],
            |row| row.get(0),
        )?;
        if !any {
            return Ok(None);
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        let now_time = self.clock.now();
        type ExecutionRow = (String, String, Option<String>, String);
        let executions: Vec<ExecutionRow> = tx
            .prepare(
                "SELECT id, project_id, branch, definition_json FROM pipeline_executions
                  WHERE status='running' AND pause_requested=0 ORDER BY created_at, id",
            )?
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        for (execution_id, project_id, branch, definition) in executions {
            let Ok(file) = serde_json::from_str::<PipelineFileV1>(&definition) else {
                continue;
            };
            if file.actions.is_empty() {
                continue;
            }
            let graph = PipelineGraph::new(&file);
            let nodes = latest_nodes(&tx, &execution_id)?;
            for &index in graph.order() {
                let id = graph.id(index).as_str();
                let Some(node) = nodes.get(id) else {
                    continue;
                };
                let Some(action) = action_of(&node.agent_json) else {
                    continue;
                };
                let claimable = match node.status {
                    NodeStatus::Waiting => {
                        let mut ready = true;
                        for &before in graph.predecessors(index) {
                            match nodes.get(graph.id(before).as_str()) {
                                Some(row) if row.status.delivered() => {
                                    if crate::persistence_service::pipeline_checkpoints::pending_for_run(
                                        &tx, &row.id,
                                    )? {
                                        ready = false;
                                    }
                                }
                                _ => ready = false,
                            }
                        }
                        ready
                    }
                    NodeStatus::Running if action.action == ActionNodeKind::WaitChecks => tx
                        .query_row(
                            "SELECT polling=0 AND next_check_at IS NOT NULL AND next_check_at<=?2
                               FROM pipeline_action_states WHERE node_run_id=?1",
                            params![node.id, now],
                            |row| row.get::<_, bool>(0),
                        )
                        .optional()?
                        .unwrap_or(false),
                    _ => false,
                };
                if !claimable {
                    continue;
                }
                if node.status == NodeStatus::Waiting {
                    let claimed = tx.execute(
                        "UPDATE pipeline_node_runs SET status='running', started_at=?2
                          WHERE id=?1 AND status='waiting'",
                        params![node.id, now],
                    )?;
                    if claimed == 0 {
                        continue;
                    }
                    let deadline = (action.action == ActionNodeKind::WaitChecks).then(|| {
                        (now_time
                            + Duration::minutes(i64::from(
                                action
                                    .timeout_minutes
                                    .unwrap_or(DEFAULT_WAIT_CHECKS_MINUTES),
                            )))
                        .to_rfc3339()
                    });
                    tx.execute(
                        "INSERT INTO pipeline_action_states(node_run_id, kind, interval_secs,
                             deadline_at, polling, updated_at)
                         VALUES(?1, ?2, ?3, ?4, 1, ?5)
                         ON CONFLICT(node_run_id) DO UPDATE SET polling=1, updated_at=excluded.updated_at",
                        params![node.id, kind_db(action.action), CHECKS_POLL_SECS, deadline, now],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE pipeline_action_states SET polling=1, updated_at=?2 WHERE node_run_id=?1",
                        params![node.id, now],
                    )?;
                }
                // What the latest delivered run of each node before it handed on; an earlier
                // run's handoff was superseded.
                let mut inputs: Vec<String> = Vec::new();
                for &before in graph.predecessors(index) {
                    let Some(row) = nodes.get(graph.id(before).as_str()) else {
                        continue;
                    };
                    let mut statement = tx.prepare(
                        "SELECT content FROM pipeline_artifacts
                          WHERE node_run_id=?1 AND recipient_agent=?2 ORDER BY created_at, id",
                    )?;
                    let handed: Vec<String> = statement
                        .query_map(params![row.id, id], |row| row.get(0))?
                        .collect::<Result<_, _>>()?;
                    inputs.extend(handed);
                }
                // A wait for checks reads the pull request upstream, even past agents.
                if action.action == ActionNodeKind::WaitChecks {
                    for other in &file.actions {
                        let upstream = graph
                            .index_of(other.id.as_str())
                            .is_some_and(|at| graph.is_downstream(at, index));
                        if other.action == ActionNodeKind::PullRequest
                            && upstream
                            && let Some(row) = nodes.get(other.id.as_str())
                            && row.status.delivered()
                        {
                            let output: Option<String> = tx.query_row(
                                "SELECT output_text FROM pipeline_node_runs WHERE id=?1",
                                [&row.id],
                                |row| row.get(0),
                            )?;
                            inputs.extend(output);
                        }
                    }
                }
                tx.commit()?;
                return Ok(Some(ActionClaim {
                    node_run_id: node.id.clone(),
                    execution_id,
                    project_id,
                    action,
                    file,
                    branch,
                    inputs,
                }));
            }
        }
        tx.commit()?;
        Ok(None)
    }

    /// Runs one claimed action node and records how it ended.
    pub(crate) async fn run_action_node(&self, claim: ActionClaim) {
        let work = async {
            match self.project_workspace_root(&claim.project_id) {
                None => ActionOutcome::Failed("The project's folder is not available.".into()),
                Some(root) => match claim.action.action {
                    ActionNodeKind::Commit => self.run_commit_node(&claim, &root).await,
                    ActionNodeKind::PullRequest => self.run_pull_request_node(&claim, &root).await,
                    ActionNodeKind::WaitChecks => self.run_wait_checks_node(&claim, &root).await,
                },
            }
        };
        let outcome = crate::orchestration::panic_guard::catching_panics(work)
            .await
            .unwrap_or_else(ActionOutcome::Failed);
        let service = self.clone();
        let stopped = tokio::task::spawn_blocking(move || {
            service
                .finish_action_node(&claim, outcome)
                .unwrap_or_else(|error| {
                    eprintln!("pipeline action node: {error}");
                    Vec::new()
                })
        })
        .await
        .unwrap_or_default();
        self.cancel_node_processes(&stopped);
        self.runtime_control.wakeup.notify_waiters();
    }

    /// Records how a node ended; returns the runs of agents a failure stopped, whose processes
    /// the caller cancels.
    fn finish_action_node(
        &self,
        claim: &ActionClaim,
        outcome: ActionOutcome,
    ) -> Result<Vec<String>, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        tx.execute(
            "UPDATE pipeline_action_states SET polling=0, updated_at=?2 WHERE node_run_id=?1",
            params![claim.node_run_id, now],
        )?;
        let running: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_node_runs WHERE id=?1 AND status='running')",
            [&claim.node_run_id],
            |row| row.get(0),
        )?;
        if !running {
            // Stopped meanwhile: nothing is handed on.
            tx.commit()?;
            return Ok(Vec::new());
        }
        // The execution stopped while the node worked: it ends cancelled, nothing else follows.
        if !execution_status(&tx, &claim.execution_id)?.is_active() {
            tx.execute(
                "UPDATE pipeline_node_runs SET status='cancelled', finished_at=?2
                  WHERE id=?1 AND status='running'",
                params![claim.node_run_id, now],
            )?;
            settle_execution(&tx, &claim.execution_id, &now)?;
            tx.commit()?;
            return Ok(Vec::new());
        }
        let id = claim.action.id.as_str();
        let mut stopped = Vec::new();
        match outcome {
            ActionOutcome::Waiting => {}
            ActionOutcome::Done(text) => {
                tx.execute(
                    "UPDATE pipeline_node_runs SET status='completed', output_text=?2, finished_at=?3
                      WHERE id=?1 AND status='running'",
                    params![claim.node_run_id, text, now],
                )?;
                let graph = PipelineGraph::new(&claim.file);
                if let Some(index) = graph.index_of(id) {
                    for &after in graph.successors(index) {
                        tx.execute(
                            "INSERT INTO pipeline_artifacts(id, execution_id, node_run_id,
                                 producer_agent, recipient_agent, artifact_type, format, content,
                                 created_at)
                             VALUES(?1, ?2, ?3, ?4, ?5, NULL, 'text', ?6, ?7)",
                            params![
                                Uuid::new_v4().to_string(),
                                claim.execution_id,
                                claim.node_run_id,
                                id,
                                graph.id(after).as_str(),
                                text,
                                now
                            ],
                        )?;
                    }
                }
            }
            ActionOutcome::Failed(error) => {
                tx.execute(
                    "UPDATE pipeline_node_runs SET status='failed', error=?2, finished_at=?3
                      WHERE id=?1 AND status='running'",
                    params![claim.node_run_id, error, now],
                )?;
                stopped = stop_execution_in(
                    &tx,
                    &claim.execution_id,
                    ExecutionStatus::Failed,
                    Some(&format!("`{id}` failed: {error}")),
                    &now,
                )?;
            }
            ActionOutcome::HookFailed(output) => {
                stopped = self.return_hook_failure(&tx, claim, &output, &now)?;
            }
        }
        settle_execution(&tx, &claim.execution_id, &now)?;
        tx.commit()?;
        Ok(stopped)
    }

    /// A hook refused the commit (`N126`, `OF7`): the node waits again, and the agent before it
    /// that wrote the files gets a correction round, or the developer is asked when it has none.
    fn return_hook_failure(
        &self,
        tx: &Connection,
        claim: &ActionClaim,
        output: &str,
        now: &str,
    ) -> Result<Vec<String>, Error> {
        let id = claim.action.id.as_str();
        tx.execute(
            "UPDATE pipeline_node_runs SET status='failed', error=?2, finished_at=?3
              WHERE id=?1 AND status='running'",
            params![
                claim.node_run_id,
                format!("{HOOK_CORRECTION}\n{output}"),
                now
            ],
        )?;
        let nodes = latest_nodes(tx, &claim.execution_id)?;
        let node = nodes
            .get(id)
            .ok_or_else(|| Error::Runtime(format!("`{id}` has no run.")))?;
        tx.execute(
            "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index, agent_version,
                 agent_json, status, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'waiting', ?7)",
            params![
                Uuid::new_v4().to_string(),
                claim.execution_id,
                id,
                node.run_index + 1,
                node.agent_version,
                node.agent_json,
                now
            ],
        )?;
        let author = self.hook_author(tx, claim)?;
        let Some(author) = author else {
            return stop_execution_in(
                tx,
                &claim.execution_id,
                ExecutionStatus::Failed,
                Some(&format!("`{id}`: {HOOK_CORRECTION}\n{output}")),
                now,
            );
        };
        // What came between the author and the commit saw the refused files: it runs again
        // after the correction, so the commit waits for all of it (a reviewer reviews the fix).
        let graph = PipelineGraph::new(&claim.file);
        if let (Some(from), Some(to)) = (
            graph.index_of(author.id.as_str()),
            graph.index_of(claim.action.id.as_str()),
        ) {
            let nodes = latest_nodes(tx, &claim.execution_id)?;
            for &between in graph.order() {
                if !(graph.is_downstream(from, between) && graph.is_downstream(between, to)) {
                    continue;
                }
                let Some(row) = nodes.get(graph.id(between).as_str()) else {
                    continue;
                };
                if row.status.delivered() {
                    tx.execute(
                        "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index,
                             agent_version, agent_json, status, created_at)
                         VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'waiting', ?7)",
                        params![
                            Uuid::new_v4().to_string(),
                            claim.execution_id,
                            row.agent_id,
                            row.run_index + 1,
                            row.agent_version,
                            row.agent_json,
                            now
                        ],
                    )?;
                }
            }
        }
        let digest = super::pipeline_loops::digest_for_hook(output);
        super::pipeline_loops::schedule_round_in(
            tx,
            &claim.execution_id,
            &author,
            ikore_contracts::loop_contract::LoopTrigger::HostCheckFailed,
            &digest,
            now,
        )?;
        Ok(Vec::new())
    }

    /// The agent before the commit node that wrote the most files it holds; the first agent
    /// before it otherwise.
    fn hook_author(
        &self,
        tx: &Connection,
        claim: &ActionClaim,
    ) -> Result<Option<AgentBlockV1>, Error> {
        let graph = PipelineGraph::new(&claim.file);
        let Some(index) = graph.index_of(claim.action.id.as_str()) else {
            return Ok(None);
        };
        let mut upstream: Vec<&AgentBlockV1> = claim
            .file
            .agents
            .iter()
            .filter(|agent| {
                graph
                    .index_of(agent.id.as_str())
                    .is_some_and(|at| graph.is_downstream(at, index))
            })
            .collect();
        let mut written: BTreeMap<String, i64> = BTreeMap::new();
        for agent in &upstream {
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM write_history
                  WHERE project=?1 AND execution=?2 AND agent_id=?3 AND state='applied'",
                params![claim.project_id, claim.execution_id, agent.id.as_str()],
                |row| row.get(0),
            )?;
            written.insert(agent.id.as_str().to_owned(), count);
        }
        upstream.sort_by_key(|agent| std::cmp::Reverse(written.get(agent.id.as_str()).copied()));
        let Some(author) = upstream.first() else {
            return Ok(None);
        };
        // The latest run's block: a saved edit of the agent applies to its correction too.
        let block = latest_nodes(tx, &claim.execution_id)?
            .get(author.id.as_str())
            .and_then(|row| serde_json::from_str::<AgentBlockV1>(&row.agent_json).ok())
            .unwrap_or_else(|| (*author).clone());
        Ok(Some(block))
    }

    /// The commit node (`N46`, `N126`, `I46`).
    async fn run_commit_node(&self, claim: &ActionClaim, root: &Path) -> ActionOutcome {
        let lock = self.git_locks().lock_for(&claim.project_id);
        let _guard = lock
            .acquire(crate::git_tool::admission::Priority::Requested)
            .await;
        match self.commit_execution_files(claim, root).await {
            Ok(Commit::Done(output)) => ActionOutcome::Done(json(&output).unwrap_or_default()),
            Ok(Commit::Hook(output)) => ActionOutcome::HookFailed(output),
            Err(error) => ActionOutcome::Failed(error),
        }
    }

    async fn commit_execution_files(
        &self,
        claim: &ActionClaim,
        root: &Path,
    ) -> Result<Commit, String> {
        let service = self.clone();
        let (project, execution) = (claim.project_id.clone(), claim.execution_id.clone());
        let files: Vec<String> = tokio::task::spawn_blocking(move || {
            let db = service.connection()?;
            crate::persistence_service::pipeline_checkpoints::files_held(&db, &project, &execution)
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
        let git = Tool::new(HostBinary::Git, root)?;
        let branch = git
            .text(&["symbolic-ref", "--short", "HEAD"], &[])
            .await
            .map_err(|_| "The project is not on a branch; the commit needs one.".to_owned())?;
        check_branch(claim, &branch)?;
        if files.is_empty() {
            return Ok(Commit::Done(CommitActionOutputV1::Failed {
                reason: CommitFailureReason::NothingToCommit,
                detail: "This execution holds no files.".into(),
            }));
        }
        let message = suggested_message(&claim.inputs, &claim.file.name);
        match self
            .commit_paths(
                &claim.project_id,
                root,
                Some(&branch),
                &files,
                &message,
                &format!("ikore-pipeline-{}", claim.node_run_id),
            )
            .await?
        {
            PathCommit::Nothing => {
                // Nothing differs from the commit (an earlier attempt may have made it before
                // the app closed): the files go back to the project all the same.
                self.release_files(claim, files.clone()).await;
                Ok(Commit::Done(CommitActionOutputV1::Failed {
                    reason: CommitFailureReason::NothingToCommit,
                    detail: "The files of this execution have no change to commit.".into(),
                }))
            }
            PathCommit::Hook(output) => Ok(Commit::Hook(output)),
            PathCommit::Committed {
                sha,
                branch,
                message,
            } => {
                // The committed files go back to the project (`N51`, rule 5).
                self.release_files(claim, files.clone()).await;
                Ok(Commit::Done(CommitActionOutputV1::Committed {
                    commit_sha: sha,
                    branch,
                    message,
                }))
            }
        }
    }

    /// Commits exactly `files` on the branch the checkout is on (it must be `expected` when
    /// given), in the developer's name, without push: a private index starts from the tip, the
    /// repository's hooks run and are never skipped (`OF7`), `commit-tree` and `update-ref` move
    /// the branch, and the developer's own index keeps what they staged. Used by the commit node
    /// (`N46`) and by the project charge, one commit per layer (`N261`).
    pub(crate) async fn commit_paths(
        &self,
        project_id: &str,
        root: &Path,
        expected: Option<&str>,
        files: &[String],
        message: &str,
        tag: &str,
    ) -> Result<PathCommit, String> {
        let git = Tool::new(HostBinary::Git, root)?;
        let branch = git
            .text(&["symbolic-ref", "--short", "HEAD"], &[])
            .await
            .map_err(|_| "The project is not on a branch; the commit needs one.".to_owned())?;
        if let Some(expected) = expected
            && expected != branch
        {
            return Err(format!(
                "The project moved to the branch `{branch}`; the commit was for `{expected}`."
            ));
        }
        if files.is_empty() {
            return Ok(PathCommit::Nothing);
        }
        let tip = git
            .run(&["rev-parse", "--verify", "-q", "HEAD"], &[])
            .await?
            .stdout
            .trim()
            .to_owned();
        let index = git
            .text(&["rev-parse", "--git-path", &format!("{tag}.index")], &[])
            .await?;
        let index = root.join(index);
        let message_file = index.with_extension("msg");
        let _cleanup = Cleanup(vec![index.clone(), message_file.clone()]);
        let _ = std::fs::remove_file(&index);
        let env = [("GIT_INDEX_FILE", index.as_os_str())];
        if !tip.is_empty() {
            git.text(&["read-tree", &tip], &env).await?;
        }
        let mut add: Vec<&str> = vec!["--literal-pathspecs", "add", "-A", "--"];
        add.extend(files.iter().map(String::as_str));
        git.text(&add, &env).await?;
        let staged = git.run(&["diff", "--cached", "--quiet"], &env).await?;
        if staged.success {
            return Ok(PathCommit::Nothing);
        }
        std::fs::write(&message_file, message).map_err(|error| error.to_string())?;
        let message_path = message_file.to_string_lossy().into_owned();
        // The repository's hooks run on the commit being made, never skipped (`OF7`).
        for hook in [
            vec!["hook", "run", "--ignore-missing", "pre-commit"],
            vec![
                "hook",
                "run",
                "--ignore-missing",
                "prepare-commit-msg",
                "--",
                &message_path,
                "message",
            ],
            vec![
                "hook",
                "run",
                "--ignore-missing",
                "commit-msg",
                "--",
                &message_path,
            ],
        ] {
            let output = git.run(&hook, &env).await?;
            if !output.success {
                return Ok(PathCommit::Hook(format!(
                    "{}: {}",
                    hook[3],
                    output_text(&output)
                )));
            }
        }
        let message = std::fs::read_to_string(&message_file).unwrap_or_else(|_| message.to_owned());
        let tree = git.text(&["write-tree"], &env).await?;
        let mut commit_args = vec!["commit-tree", tree.as_str()];
        if !tip.is_empty() {
            commit_args.extend(["-p", tip.as_str()]);
        }
        commit_args.extend(["-F", message_path.as_str()]);
        let sha = git.text(&commit_args, &env).await?;
        let reference = format!("refs/heads/{branch}");
        let old = if tip.is_empty() {
            "0000000000000000000000000000000000000000"
        } else {
            tip.as_str()
        };
        // Marked before the branch moves, so the HEAD watcher sees the app's own commit.
        let sky = crate::sky_host::app::sky_app(self.database_path());
        sky.attach_persistence(self.clone());
        sky.mark_app_commit_head(project_id, &branch, &sha);
        if let Err(error) = git.text(&["update-ref", &reference, &sha, old], &[]).await {
            sky.unmark_app_commit_head(project_id, &branch, &sha);
            return Err(error);
        }
        let _ = self.acknowledge_checkout_commit(project_id, &branch, &sha);
        self.reconcile_index(&git, files, &tip, &sha).await;
        let _ = git
            .run(&["hook", "run", "--ignore-missing", "post-commit"], &[])
            .await;
        Ok(PathCommit::Committed {
            sha,
            branch,
            message: message.trim().to_owned(),
        })
    }

    /// The newest commit of the checkout's branch whose message holds `needle`, if any.
    pub(crate) async fn find_commit_with(&self, root: &Path, needle: &str) -> Option<String> {
        let git = Tool::new(HostBinary::Git, root).ok()?;
        git.text(
            &[
                "log",
                "-1",
                "--format=%H",
                "--fixed-strings",
                "--grep",
                needle,
            ],
            &[],
        )
        .await
        .ok()
        .filter(|sha| !sha.is_empty())
    }

    /// Gives files the execution held back to the project.
    async fn release_files(&self, claim: &ActionClaim, files: Vec<String>) {
        let service = self.clone();
        let (project, execution) = (claim.project_id.clone(), claim.execution_id.clone());
        let _ = tokio::task::spawn_blocking(move || -> Result<(), Error> {
            let db = service.connection()?;
            for path in files {
                db.execute(
                    "DELETE FROM write_owners WHERE project=?1 AND execution=?2 AND path=?3",
                    params![project, execution, path],
                )?;
            }
            Ok(())
        })
        .await;
        self.runtime_control.wakeup.notify_waiters();
    }

    /// Brings the developer's index in line for each committed path it did not stage itself:
    /// an entry that still matches the old commit moves to the new one; anything else stays.
    async fn reconcile_index(&self, git: &Tool, files: &[String], old: &str, new: &str) {
        for path in files {
            let staged = git
                .run(&["--literal-pathspecs", "ls-files", "-s", "--", path], &[])
                .await
                .map(|output| output.stdout)
                .unwrap_or_default();
            let staged = staged.split_whitespace().nth(1).map(str::to_owned);
            let before = if old.is_empty() {
                None
            } else {
                git.text(
                    &["rev-parse", "-q", "--verify", &format!("{old}:{path}")],
                    &[],
                )
                .await
                .ok()
            };
            if staged != before {
                continue;
            }
            match git
                .text(&["ls-tree", new, "--", path], &[])
                .await
                .ok()
                .filter(|line| !line.is_empty())
            {
                Some(line) => {
                    let mut parts = line.split_whitespace();
                    let (Some(mode), _, Some(oid)) = (parts.next(), parts.next(), parts.next())
                    else {
                        continue;
                    };
                    let info = format!("{mode},{oid},{path}");
                    let _ = git
                        .run(&["update-index", "--add", "--cacheinfo", &info], &[])
                        .await;
                }
                None => {
                    let _ = git
                        .run(&["update-index", "--force-remove", "--", path], &[])
                        .await;
                }
            }
        }
    }

    /// The pull request node (`N126`, `I46`).
    async fn run_pull_request_node(&self, claim: &ActionClaim, root: &Path) -> ActionOutcome {
        match self.open_pull_request(claim, root).await {
            Ok(output) => ActionOutcome::Done(json(&output).unwrap_or_default()),
            Err(error) => ActionOutcome::Failed(error),
        }
    }

    async fn open_pull_request(
        &self,
        claim: &ActionClaim,
        root: &Path,
    ) -> Result<PullRequestOutputV1, String> {
        let git = Tool::new(HostBinary::Git, root)?;
        let branch = git
            .text(&["symbolic-ref", "--short", "HEAD"], &[])
            .await
            .map_err(|_| "The project is not on a branch; a pull request needs one.".to_owned())?;
        check_branch(claim, &branch)?;
        let base = match &claim.action.base_branch {
            Some(base) => base.clone(),
            None => git
                .text(
                    &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
                    &[],
                )
                .await
                .ok()
                .and_then(|text| text.strip_prefix("origin/").map(str::to_owned))
                .unwrap_or_else(|| "main".to_owned()),
        };
        if base == branch {
            return Err(format!(
                "The branch `{branch}` is the base branch of the pull request."
            ));
        }
        let pushed = crate::git_tool::execute_push_for_project(
            self,
            self.git_locks(),
            None,
            &claim.project_id,
            None,
        )
        .await
        .map_err(|error| error.to_string())?;
        if pushed.status != crate::git_tool::GitOperationStatus::Succeeded {
            let reasons: Vec<String> = pushed
                .violations
                .iter()
                .map(|violation| violation.message.clone())
                .collect();
            return Err(format!(
                "The push did not go through: {}",
                reasons.join("; ")
            ));
        }
        let range = format!("origin/{base}..HEAD");
        let summaries = git
            .text(&["log", "--format=%s", &range], &[])
            .await
            .unwrap_or_default();
        let changed = git
            .text(
                &["diff", "--name-only", &format!("origin/{base}...HEAD")],
                &[],
            )
            .await
            .unwrap_or_default();
        let title = claim
            .inputs
            .iter()
            .rev()
            .find_map(|input| first_line(input))
            .or_else(|| summaries.lines().next().map(str::to_owned))
            .unwrap_or_else(|| claim.file.name.clone());
        let mut body = String::from("## Commits\n");
        for line in summaries.lines() {
            body.push_str(&format!("- {line}\n"));
        }
        body.push_str("\n## Changed files\n");
        for line in changed.lines() {
            body.push_str(&format!("- `{line}`\n"));
        }
        if let Some(issue) = &claim.action.linked_issue {
            let number = issue.trim_start_matches('#');
            if number.chars().all(|c| c.is_ascii_digit()) {
                body.push_str(&format!("\nCloses #{number}\n"));
            } else {
                body.push_str(&format!("\nLinked issue: {issue}\n"));
            }
        }
        let body_file = std::env::temp_dir().join(format!("ikore-pr-{}.md", claim.node_run_id));
        std::fs::write(&body_file, body).map_err(|error| error.to_string())?;
        let _cleanup = Cleanup(vec![body_file.clone()]);
        let gh = Tool::new(HostBinary::Gh, root)?;
        let body_path = body_file.to_string_lossy().into_owned();
        let created = gh
            .run(
                &[
                    "pr",
                    "create",
                    "--base",
                    &base,
                    "--head",
                    &branch,
                    "--title",
                    &title,
                    "--body-file",
                    &body_path,
                ],
                &[],
            )
            .await?;
        let url = if created.success {
            created
                .stdout
                .lines()
                .rev()
                .find(|line| line.trim_start().starts_with("http"))
                .map(|line| line.trim().to_owned())
                .ok_or_else(|| "gh did not print the pull request's address.".to_owned())?
        } else if output_text(&created).contains("already exists") {
            let view = gh
                .text(&["pr", "view", &branch, "--json", "url", "-q", ".url"], &[])
                .await?;
            view.trim().to_owned()
        } else {
            return Err(format!(
                "gh could not open the pull request: {}",
                output_text(&created)
            ));
        };
        let number = url
            .rsplit('/')
            .next()
            .and_then(|tail| tail.parse::<u64>().ok());
        Ok(PullRequestOutputV1::Created { url, number })
    }

    /// One read of the checks of the pull request before this node (`N127`, `I47`).
    async fn run_wait_checks_node(&self, claim: &ActionClaim, root: &Path) -> ActionOutcome {
        let service = self.clone();
        let node = claim.node_run_id.clone();
        let state = tokio::task::spawn_blocking(move || -> Result<_, Error> {
            let db = service.connection()?;
            Ok(db.query_row(
                "SELECT interval_secs, checks_json, deadline_at, empty_polls
                   FROM pipeline_action_states WHERE node_run_id=?1",
                [&node],
                |row| {
                    Ok((
                        row.get::<_, u32>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, u32>(3)?,
                    ))
                },
            )?)
        })
        .await;
        let Ok(Ok((interval, previous, deadline, empty_polls))) = state else {
            return ActionOutcome::Failed("The node's state is unreadable.".into());
        };
        let now = self.clock.now();
        if deadline
            .as_deref()
            .and_then(parse_time)
            .is_some_and(|deadline| now >= deadline)
        {
            return ActionOutcome::Failed(format!(
                "The checks did not finish within {} minutes.",
                claim
                    .action
                    .timeout_minutes
                    .unwrap_or(DEFAULT_WAIT_CHECKS_MINUTES)
            ));
        }
        let Some(number) = pull_request_number(&claim.inputs) else {
            return ActionOutcome::Failed(
                "No pull request reached this node; link it after a pull request node.".into(),
            );
        };
        let previous: Option<Vec<CheckState>> =
            previous.and_then(|text| serde_json::from_str(&text).ok());
        let read = match Tool::new(HostBinary::Gh, root) {
            Ok(gh) => {
                gh.run(
                    &["pr", "checks", &number.to_string(), "--json", "name,bucket"],
                    &[],
                )
                .await
            }
            Err(error) => Err(error),
        };
        let parsed = read.as_ref().ok().and_then(parse_checks);
        let (checks, warning, outcome) = match (parsed, &read) {
            (Some(checks), _) => {
                let outcome = if previous.as_ref() == Some(&checks) {
                    PollOutcome::Unchanged
                } else {
                    PollOutcome::Changed
                };
                (Some(checks), None, outcome)
            }
            (None, Ok(output)) if output_text(output).to_lowercase().contains("rate limit") => (
                None,
                Some("GitHub's rate limit answered; this is the last known state.".to_owned()),
                PollOutcome::Failed,
            ),
            (None, Ok(output)) => (
                None,
                Some(format!(
                    "The checks could not be read: {}",
                    first_line(&output_text(output)).unwrap_or_default()
                )),
                PollOutcome::Failed,
            ),
            (None, Err(error)) => (
                None,
                Some(format!("The checks could not be read: {error}")),
                PollOutcome::Failed,
            ),
        };
        let current = checks.clone().or(previous).unwrap_or_default();
        let empty_polls = if checks.as_ref().is_some_and(Vec::is_empty) {
            empty_polls + 1
        } else {
            empty_polls
        };
        let verdict = checks_verdict(&current);
        let finished = match &verdict {
            ChecksVerdict::Passed { total: 0 } => empty_polls >= EMPTY_POLLS_BEFORE_NO_CHECKS,
            ChecksVerdict::Passed { .. } | ChecksVerdict::Failed { .. } => checks.is_some(),
            ChecksVerdict::Pending { .. } => false,
        };
        if finished {
            return match verdict {
                ChecksVerdict::Failed { names } => {
                    ActionOutcome::Failed(format!("These checks failed: {}.", names.join(", ")))
                }
                ChecksVerdict::Passed { total } => ActionOutcome::Done(
                    serde_json::json!({ "checks": "passed", "total": total }).to_string(),
                ),
                ChecksVerdict::Pending { .. } => ActionOutcome::Waiting,
            };
        }
        let (done, total) = match verdict {
            ChecksVerdict::Pending { done, total } => (done, total),
            ChecksVerdict::Passed { total } => (total, total),
            ChecksVerdict::Failed { .. } => (current.len(), current.len()),
        };
        let next = next_poll_secs(interval, outcome);
        let next_at = (now + Duration::seconds(i64::from(next))).to_rfc3339();
        let progress = format!("waiting for checks ({done} of {total})");
        let checks_json = serde_json::to_string(&current).unwrap_or_else(|_| "[]".into());
        let service = self.clone();
        let node = claim.node_run_id.clone();
        let stamp = now.to_rfc3339();
        let _ = tokio::task::spawn_blocking(move || -> Result<(), Error> {
            service.connection()?.execute(
                "UPDATE pipeline_action_states
                    SET interval_secs=?2, next_check_at=?3, progress=?4, warning=?5, checks_json=?6,
                        empty_polls=?7, updated_at=?8
                  WHERE node_run_id=?1",
                params![
                    node,
                    next,
                    next_at,
                    progress,
                    warning,
                    checks_json,
                    empty_polls,
                    stamp
                ],
            )?;
            Ok(())
        })
        .await;
        ActionOutcome::Waiting
    }
}

enum Commit {
    Done(CommitActionOutputV1),
    Hook(String),
}

/// What committing a set of paths did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PathCommit {
    Committed {
        sha: String,
        branch: String,
        message: String,
    },
    /// Nothing differed from the branch tip.
    Nothing,
    /// A hook refused the commit, with its output.
    Hook(String),
}

struct Cleanup(Vec<PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The project must still be on the branch the execution ran on: its agents' files belong there.
fn check_branch(claim: &ActionClaim, current: &str) -> Result<(), String> {
    match &claim.branch {
        Some(branch) if branch != current => Err(format!(
            "The project moved to the branch `{current}` while the execution ran on `{branch}`."
        )),
        _ => Ok(()),
    }
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(120).collect())
}

/// The commit message the agent before the node suggested, or a plain one.
fn suggested_message(inputs: &[String], pipeline: &str) -> String {
    let suggested = inputs
        .iter()
        .rev()
        .map(|input| input.trim())
        .find(|input| !input.is_empty());
    match suggested {
        Some(text) => format!("{}\n", text.chars().take(4000).collect::<String>()),
        None => format!("Update from the pipeline {pipeline}\n"),
    }
}

/// The checks `gh pr checks --json name,bucket` printed. `gh` reports a pull request with no
/// check as an error ("no checks reported on the '…' branch"): that is an empty set.
pub(crate) fn parse_checks(output: &CommandOutput) -> Option<Vec<CheckState>> {
    if let Ok(checks) = serde_json::from_str::<Vec<CheckState>>(output.stdout.trim()) {
        return Some(checks);
    }
    output_text(output)
        .to_lowercase()
        .contains("no checks reported")
        .then(Vec::new)
}

/// The number of the pull request a pull request node handed on.
fn pull_request_number(inputs: &[String]) -> Option<u64> {
    inputs.iter().rev().find_map(|input| {
        match serde_json::from_str::<PullRequestOutputV1>(input).ok()? {
            PullRequestOutputV1::Created { number, url } => {
                number.or_else(|| url.rsplit('/').next()?.parse().ok())
            }
            PullRequestOutputV1::Failed { .. } => None,
        }
    })
}

#[cfg(test)]
#[path = "actions_tests.rs"]
mod tests;
