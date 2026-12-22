//! The host-controlled return loop of repository pipeline agents (`N213`–`N220`, `F28 3B`).
//! A module of `persistence_service`, beside the graph engine.
//!
//! After an agent delivers, the host judges the delivery: the answer must match its declared
//! output (`invalidArtifact`), the block's checks must pass (`hostCheckFailed`, `F28-Q54`), a
//! reviewer linked with `reviewer_returns_to_author` must approve (`reviewerRejected`), and no
//! protected check file may have changed (`N216`). A failed judgement with its trigger on sends
//! the agent back as a new run of the same block with only the failing excerpt (`N215`); the
//! agent never decides the verdict nor counts its rounds. Two automatic rounds by default
//! (`N217`); then the execution pauses with "One more round", "Edit and approve" and "Stop"
//! (`N218`), each answered once per command id. Rounds never renew time, turns, tokens or Sky
//! searches: the time already spent is carried, and every round of an agent uses one Sky key.

use std::collections::BTreeMap;
use std::path::Path;

use ikore_contracts::loop_contract::{
    LoopConfigV1, LoopExhaustedAction, LoopFailureDigestV1, LoopSessionMode, LoopTrigger,
};
use ikore_contracts::pipeline_file::{AgentBlockV1, LinkKind, PipelineFileV1};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::pipeline_engine::{execution_status, json, latest_nodes, now_text};
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::orchestration::ContentSha256;
use crate::pipeline_files::digest;
use crate::pipeline_files::execution::ExecutionStatus;

/// State, automatic and manual rounds, last trigger, last excerpt and exhaustion reason.
type LoopRow = (
    String,
    u32,
    u32,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// The block's loop when it is on.
pub(crate) fn active_loop(block: &AgentBlockV1) -> Option<&LoopConfigV1> {
    block.loop_config.as_ref().filter(|config| config.enabled)
}

pub(crate) const fn trigger_db(trigger: LoopTrigger) -> &'static str {
    match trigger {
        LoopTrigger::HostCheckFailed => "host_check_failed",
        LoopTrigger::InvalidArtifact => "invalid_artifact",
        LoopTrigger::ReviewerRejected => "reviewer_rejected",
    }
}

/// The agent a reviewer sends work back to, when it is one.
pub(crate) fn reviewed_author<'a>(file: &'a PipelineFileV1, reviewer: &str) -> Option<&'a str> {
    file.links
        .iter()
        .find(|link| {
            link.kind == LinkKind::ReviewerReturnsToAuthor && link.from.as_str() == reviewer
        })
        .map(|link| link.to.as_str())
}

/// Hashes of the files the protected patterns reach, for comparison after a round (`N216`).
/// `None` when the set cannot be delimited (no pattern while checks exist): the round must not
/// be allowed to write.
pub(crate) fn protected_snapshot(
    root: &Path,
    config: &LoopConfigV1,
) -> Option<BTreeMap<String, String>> {
    if config.protected_files.lifted_when_task_writes_tests {
        return Some(BTreeMap::new());
    }
    if config.protected_files.patterns.is_empty() {
        return if config.checks.is_empty() {
            Some(BTreeMap::new())
        } else {
            None
        };
    }
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in &config.protected_files.patterns {
        let glob = globset::GlobBuilder::new(pattern)
            .case_insensitive(true)
            .literal_separator(false)
            .build()
            .ok()?;
        builder.add(glob);
    }
    let set = builder.build().ok()?;
    let mut hashes = BTreeMap::new();
    for entry in walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !(entry.depth() > 0 && (name == ".git" || name == "target" || name == "node_modules"))
        })
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
    {
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        if set.is_match(&relative) {
            let bytes = std::fs::read(entry.path()).unwrap_or_default();
            hashes.insert(relative, ContentSha256::of(&bytes).as_str().to_owned());
        }
    }
    Some(hashes)
}

/// Reasons a developer pause carries when it came from the agent's time limit (`N43`): "One more
/// round" then grants a fresh time allowance for that round only.
pub(crate) const TIME_LIMIT_PREFIX: &str = "Time limit: ";

/// Copies the protected files' bytes into `dir` before a round, bounded so a large test tree
/// never fills the disk: files above 1 MiB, or past 8 MiB in all, are only hashed (their change
/// still fails the round, but they are not put back).
pub(crate) fn store_originals(root: &Path, hashes: &BTreeMap<String, String>, dir: &Path) {
    const MAX_FILE: u64 = 1024 * 1024;
    const MAX_TOTAL: u64 = 8 * 1024 * 1024;
    let mut total = 0;
    for path in hashes.keys() {
        let full = root.join(path);
        let Ok(meta) = std::fs::metadata(&full) else {
            continue;
        };
        if meta.len() > MAX_FILE || total + meta.len() > MAX_TOTAL {
            continue;
        }
        let target = dir.join(path);
        if target
            .parent()
            .is_some_and(|parent| std::fs::create_dir_all(parent).is_ok())
            && std::fs::copy(&full, &target).is_ok()
        {
            total += meta.len();
        }
    }
}

/// Puts the protected files a round changed back as they were, after keeping the round's
/// version under `keep`. A file the round created is moved there. Returns the paths restored.
pub(crate) fn restore_protected(
    root: &Path,
    changed: &[String],
    before: &BTreeMap<String, String>,
    originals: &Path,
    keep: &Path,
) -> Vec<String> {
    let mut restored = Vec::new();
    for path in changed {
        let full = root.join(path);
        let kept = keep.join(path);
        // Nothing is overwritten unless the round's version is safe.
        if full.is_file()
            && (kept
                .parent()
                .is_none_or(|parent| std::fs::create_dir_all(parent).is_err())
                || std::fs::copy(&full, &kept).is_err())
        {
            continue;
        }
        let original = originals.join(path);
        let done = if original.is_file() {
            std::fs::copy(&original, &full).is_ok()
        } else if before.contains_key(path) || !full.exists() {
            // Too large to hold: its change fails the round but it is not put back.
            false
        } else {
            // Created by the round: its copy is kept, the repository goes back to without it.
            std::fs::remove_file(&full).is_ok()
        };
        if done {
            restored.push(path.clone());
        }
    }
    restored
}

/// What a round guards, as written before it started (`N216`).
pub(crate) struct StoredGuard {
    pub(crate) hashes: BTreeMap<String, String>,
    pub(crate) refusal_mark: i64,
    pub(crate) history_mark: i64,
}

pub(crate) fn save_round_guard(
    db: &Connection,
    node_run_id: &str,
    execution_id: &str,
    agent_id: &str,
    guard: &StoredGuard,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "INSERT OR REPLACE INTO pipeline_round_guards(node_run_id, execution_id, agent_id,
             hashes_json, refusal_mark, history_mark, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            node_run_id,
            execution_id,
            agent_id,
            json(&guard.hashes)?,
            guard.refusal_mark,
            guard.history_mark,
            now
        ],
    )?;
    Ok(())
}

pub(crate) fn load_round_guard(
    db: &Connection,
    node_run_id: &str,
) -> Result<Option<StoredGuard>, Error> {
    let row: Option<(String, i64, i64)> = db
        .query_row(
            "SELECT hashes_json, refusal_mark, history_mark FROM pipeline_round_guards
              WHERE node_run_id=?1",
            [node_run_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    row.map(|(hashes, refusal_mark, history_mark)| {
        Ok(StoredGuard {
            hashes: serde_json::from_str(&hashes)
                .map_err(|error| Error::Runtime(format!("Round guard unreadable: {error}")))?,
            refusal_mark,
            history_mark,
        })
    })
    .transpose()
}

pub(crate) fn delete_round_guard(db: &Connection, node_run_id: &str) -> Result<(), Error> {
    db.execute(
        "DELETE FROM pipeline_round_guards WHERE node_run_id=?1",
        [node_run_id],
    )?;
    Ok(())
}

/// True when the file's current bytes are what the developer saved through the app during the
/// round: that change is theirs, so it is neither undone nor charged to the agent (`N216`).
pub(crate) fn developer_saved(
    db: &Connection,
    project_id: &str,
    since_seq: i64,
    path: &str,
    current_hash: Option<&str>,
) -> Result<bool, Error> {
    let Some(current) = current_hash else {
        return Ok(false);
    };
    Ok(db
        .query_row(
            "SELECT 1 FROM pipeline_developer_saves
              WHERE project_id=?1 AND id > ?2 AND path=?3 AND after_hash=?4",
            params![project_id, since_seq, path, current],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Notes a file the developer saved in the app, while some round of the project is guarded.
pub(crate) fn note_developer_save(
    db: &Connection,
    project_id: &str,
    path: &str,
    after: Option<&[u8]>,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "INSERT INTO pipeline_developer_saves(project_id, path, after_hash, saved_at)
         SELECT ?1, ?2, ?3, ?4
          WHERE EXISTS(SELECT 1 FROM pipeline_round_guards g
                         JOIN pipeline_executions e ON e.id=g.execution_id
                        WHERE e.project_id=?1)",
        params![
            project_id,
            path.replace('\\', "/"),
            after.map(|bytes| ContentSha256::of(bytes).as_str().to_owned()),
            now
        ],
    )?;
    Ok(())
}

/// Carries a round's record to the run that repeats it (a retry after a crash or hang, a resume
/// after the app closed, or a run the developer asked for): the repeat keeps the excerpt, the
/// guard of the protected files and the session rule of the round it repeats.
pub(crate) fn inherit_round(
    db: &Connection,
    from_run: &str,
    to_run: &str,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "INSERT OR IGNORE INTO pipeline_loop_rounds(node_run_id, execution_id, agent_id, trigger,
             kind, session_mode, digest_json, created_at)
         SELECT ?2, execution_id, agent_id, trigger, kind, 'new_session', digest_json, ?3
           FROM pipeline_loop_rounds WHERE node_run_id=?1",
        params![from_run, to_run, now],
    )?;
    Ok(())
}

/// How many times in a row the agent's runs waited for `reason` since its last delivery.
pub(crate) fn waits_in_a_row(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    reason: WaitReason,
) -> Result<u32, Error> {
    Ok(db.query_row(
        "SELECT COUNT(*) FROM pipeline_node_waits w JOIN pipeline_node_runs r ON r.id=w.node_run_id
          WHERE w.execution_id=?1 AND w.agent_id=?2 AND w.reason=?3
            AND r.run_index > COALESCE((SELECT MAX(run_index) FROM pipeline_node_runs
                WHERE execution_id=?1 AND agent_id=?2 AND status='completed'), 0)",
        params![execution_id, agent_id, reason.as_db()],
        |row| row.get(0),
    )?)
}

/// Protected files a round changed, created or deleted.
pub(crate) fn protected_changes(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut changed: Vec<String> = before
        .iter()
        .filter(|(path, hash)| after.get(*path) != Some(hash))
        .map(|(path, _)| path.clone())
        .collect();
    changed.extend(
        after
            .keys()
            .filter(|path| !before.contains_key(*path))
            .cloned(),
    );
    changed.sort();
    changed
}

/// What the host decided about one delivery.
pub(crate) enum RoundDecision {
    /// A new run of the block waits with the excerpt.
    Scheduled,
    /// No automatic round is left: the execution pauses for the developer (`N218`).
    Exhausted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoopStateView {
    pub agent_id: String,
    pub state: String,
    pub auto_rounds_used: u32,
    pub manual_rounds_used: u32,
    /// The run the agent is on and how many it may take: "run X of Y" (`N220`).
    pub run_index: u32,
    pub runs_max: u32,
    pub last_trigger: Option<String>,
    pub last_digest: Option<LoopFailureDigestV1>,
    pub exhausted_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum LoopActionOutcome {
    Applied,
    /// The same command id was already applied; nothing changed (`CommandReceiptV1`).
    Duplicate {
        first_outcome: String,
    },
    Refused {
        reason: String,
    },
}

fn ensure_state(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "INSERT OR IGNORE INTO pipeline_node_loops(execution_id, agent_id, state, updated_at)
         VALUES(?1, ?2, 'idle', ?3)",
        params![execution_id, agent_id, now],
    )?;
    Ok(())
}

/// Adds the time a run spent to what the agent already used in this execution.
pub(crate) fn add_elapsed(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    elapsed_ms: u64,
    now: &str,
) -> Result<(), Error> {
    ensure_state(db, execution_id, agent_id, now)?;
    db.execute(
        "UPDATE pipeline_node_loops SET elapsed_ms=elapsed_ms+?3, updated_at=?4
          WHERE execution_id=?1 AND agent_id=?2",
        params![
            execution_id,
            agent_id,
            i64::try_from(elapsed_ms).unwrap_or(i64::MAX),
            now
        ],
    )?;
    Ok(())
}

/// Time the agent already spent in this execution, carried into its rounds (`N217`).
pub(crate) fn elapsed_ms(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
) -> Result<u64, Error> {
    Ok(db
        .query_row(
            "SELECT elapsed_ms FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
            params![execution_id, agent_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .map_or(0, |ms| u64::try_from(ms).unwrap_or(0)))
}

/// The excerpt the current run of a block carries, when it is a return round.
pub(crate) fn round_of(
    db: &Connection,
    node_run_id: &str,
) -> Result<Option<LoopFailureDigestV1>, Error> {
    let text: Option<String> = db
        .query_row(
            "SELECT digest_json FROM pipeline_loop_rounds WHERE node_run_id=?1",
            [node_run_id],
            |row| row.get(0),
        )
        .optional()?;
    text.map(|text| {
        serde_json::from_str(&text)
            .map_err(|error| Error::Runtime(format!("Loop excerpt unreadable: {error}")))
    })
    .transpose()
}

/// Inserts the next run of `agent_id` with the excerpt it carries.
fn insert_round(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    trigger: LoopTrigger,
    digest: &LoopFailureDigestV1,
    manual: bool,
    now: &str,
) -> Result<(), Error> {
    let nodes = latest_nodes(db, execution_id)?;
    let node = nodes
        .get(agent_id)
        .ok_or_else(|| Error::Runtime(format!("`{agent_id}` has no run to repeat.")))?;
    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index, agent_version,
             agent_json, status, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'waiting', ?7)",
        params![
            id,
            execution_id,
            agent_id,
            node.run_index + 1,
            node.agent_version,
            node.agent_json,
            now
        ],
    )?;
    db.execute(
        "INSERT INTO pipeline_loop_rounds(node_run_id, execution_id, agent_id, trigger, kind,
             session_mode, digest_json, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, 'new_session', ?6, ?7)",
        params![
            id,
            execution_id,
            agent_id,
            trigger_db(trigger),
            if manual { "manual" } else { "automatic" },
            json(digest)?,
            now
        ],
    )?;
    Ok(())
}

/// Sends the block back for another round when one is left, or pauses the execution.
pub(crate) fn schedule_round_in(
    db: &Connection,
    execution_id: &str,
    block: &AgentBlockV1,
    trigger: LoopTrigger,
    digest: &LoopFailureDigestV1,
    now: &str,
) -> Result<RoundDecision, Error> {
    let agent_id = block.id.as_str();
    let config = active_loop(block).cloned().unwrap_or(LoopConfigV1 {
        enabled: false,
        triggers: Default::default(),
        session_mode: LoopSessionMode::NewSession,
        max_auto_rounds: 0,
        protected_files: Default::default(),
        checks: Vec::new(),
    });
    ensure_state(db, execution_id, agent_id, now)?;
    let used: u32 = db.query_row(
        "SELECT auto_rounds_used FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
        params![execution_id, agent_id],
        |row| row.get(0),
    )?;
    let digest = &digest::bounded(digest.clone());
    let digest_json = json(digest)?;
    if config.enabled && used < u32::from(config.max_auto_rounds) {
        insert_round(db, execution_id, agent_id, trigger, digest, false, now)?;
        db.execute(
            "UPDATE pipeline_node_loops
                SET state='round_scheduled', auto_rounds_used=auto_rounds_used+1, last_trigger=?3,
                    last_digest_json=?4, exhausted_reason=NULL, updated_at=?5
              WHERE execution_id=?1 AND agent_id=?2",
            params![
                execution_id,
                agent_id,
                trigger_db(trigger),
                digest_json,
                now
            ],
        )?;
        return Ok(RoundDecision::Scheduled);
    }
    db.execute(
        "UPDATE pipeline_node_loops
            SET state='exhausted', last_trigger=?3, last_digest_json=?4, exhausted_reason=?5,
                updated_at=?6
          WHERE execution_id=?1 AND agent_id=?2",
        params![
            execution_id,
            agent_id,
            trigger_db(trigger),
            digest_json,
            format!(
                "`{agent_id}` still fails after {used} automatic round(s): {}",
                digest::render(digest).lines().next().unwrap_or_default()
            ),
            now
        ],
    )?;
    db.execute(
        "UPDATE pipeline_executions SET status='paused', updated_at=?2 WHERE id=?1 AND status='running'",
        params![execution_id, now],
    )?;
    super::pipeline_checkpoints::create_checkpoint_in(
        db,
        execution_id,
        block,
        super::pipeline_checkpoints::CheckpointKind::LoopExhausted,
        None,
        None,
        Some(&digest::render(digest)),
        now,
    )?;
    Ok(RoundDecision::Exhausted)
}

/// Stops a round that cannot run safely and asks the developer (`F28-Q42`, `N64`).
pub(crate) fn pause_for_developer_in(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    reason: &str,
    now: &str,
) -> Result<(), Error> {
    ensure_state(db, execution_id, agent_id, now)?;
    db.execute(
        "UPDATE pipeline_node_loops
            SET state='exhausted', exhausted_reason=?3, updated_at=?4, last_digest_json=NULL,
                last_trigger=?5
          WHERE execution_id=?1 AND agent_id=?2",
        params![
            execution_id,
            agent_id,
            reason,
            now,
            if reason.starts_with(TIME_LIMIT_PREFIX) {
                "time_limit"
            } else {
                "developer"
            }
        ],
    )?;
    db.execute(
        "UPDATE pipeline_executions SET status='paused', updated_at=?2 WHERE id=?1 AND status='running'",
        params![execution_id, now],
    )?;
    if let Some(node) = latest_nodes(db, execution_id)?.get(agent_id)
        && let Ok(block) = serde_json::from_str::<AgentBlockV1>(&node.agent_json)
    {
        super::pipeline_checkpoints::create_checkpoint_in(
            db,
            execution_id,
            &block,
            super::pipeline_checkpoints::CheckpointKind::LoopExhausted,
            None,
            None,
            Some(reason),
            now,
        )?;
    }
    Ok(())
}

/// The native session a return round resumes, if any. Only a block asking for the same session,
/// on a CLI that really resumes a pipeline session (`F28-Q45`), with an earlier run that left
/// its session id, resumes; the round's record says which mode it ran in (`N220`).
pub(crate) fn round_resume_session(
    db: &Connection,
    claim: &super::pipeline_engine::NodeClaim,
    backend: ikore_terminal::CliBackend,
) -> Result<Option<String>, Error> {
    let Some(config) = active_loop(&claim.agent) else {
        return Ok(None);
    };
    if round_of(db, &claim.node_run_id)?.is_none()
        || config.session_mode != LoopSessionMode::SameSession
        || !ikore_terminal::resume_capability(backend).can_resume_pipeline_session
    {
        return Ok(None);
    }
    let session: Option<String> = db
        .query_row(
            "SELECT t.native_session_id FROM pipeline_node_runs n
               JOIN terminal_runs t ON t.id=n.terminal_run_id
              WHERE n.execution_id=?1 AND n.agent_id=?2 AND n.run_index=?3",
            params![
                claim.execution_id,
                claim.agent.id.as_str(),
                claim.run_index.saturating_sub(1)
            ],
            |row| row.get(0),
        )
        .optional()?
        .flatten()
        .filter(|id: &String| !id.trim().is_empty());
    if session.is_some() {
        db.execute(
            "UPDATE pipeline_loop_rounds SET session_mode='same_session' WHERE node_run_id=?1",
            [&claim.node_run_id],
        )?;
    }
    Ok(session)
}

/// The correction a failed commit hook sends back: the hook's output and the rule that the
/// agent never skips the hook nor commits (`N126`, `OF7`).
pub(crate) fn digest_for_hook(output: &str) -> LoopFailureDigestV1 {
    digest::from_hook_failure(super::pipeline_actions::HOOK_CORRECTION, output)
}

/// Why a failed run of an agent runs again by itself (`N41`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitReason {
    /// The account's quota ran out: the next run waits for the reset.
    Quota,
    /// The CLI crashed or hung: one more attempt.
    Retry,
}

impl WaitReason {
    const fn as_db(self) -> &'static str {
        match self {
            Self::Quota => "quota",
            Self::Retry => "retry",
        }
    }
}

/// True while a waiting run must not be claimed yet.
pub(crate) fn held_until_later(
    db: &Connection,
    node_run_id: &str,
    now: &str,
) -> Result<bool, Error> {
    Ok(db
        .query_row(
            "SELECT not_before > ?2 FROM pipeline_node_waits WHERE node_run_id=?1",
            params![node_run_id, now],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// Inserts the next run of an agent that failed for a reason the host reacts to by itself
/// (`N41`). It is the same block and version; it is not a return round and carries no excerpt.
pub(crate) fn requeue_in(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    reason: WaitReason,
    not_before: &str,
    detail: &str,
    now: &str,
) -> Result<(), Error> {
    let nodes = latest_nodes(db, execution_id)?;
    let node = nodes
        .get(agent_id)
        .ok_or_else(|| Error::Runtime(format!("`{agent_id}` has no run to repeat.")))?;
    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index, agent_version,
             agent_json, status, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'waiting', ?7)",
        params![
            id,
            execution_id,
            agent_id,
            node.run_index + 1,
            node.agent_version,
            node.agent_json,
            now
        ],
    )?;
    db.execute(
        "INSERT INTO pipeline_node_waits(node_run_id, execution_id, agent_id, reason, not_before,
             detail, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            execution_id,
            agent_id,
            reason.as_db(),
            not_before,
            detail,
            now
        ],
    )?;
    inherit_round(db, &node.id, &id, now)?;
    Ok(())
}

/// The marker an author puts on its own line to contest a reviewer's finding (`N299`).
pub(crate) const CONTEST_MARKER: &str = "CONTEST ";

/// Splits an author's answer into the answer proper and the findings it contests, each with its
/// evidence: lines `CONTEST <finding id>: <evidence>` (`N299`).
pub(crate) fn split_contests(raw: &str) -> (String, BTreeMap<String, String>) {
    let mut kept = Vec::new();
    let mut contested = BTreeMap::new();
    for line in raw.lines() {
        if let Some(rest) = line.trim_start().strip_prefix(CONTEST_MARKER)
            && let Some((id, evidence)) = rest.split_once(':')
            && !id.trim().is_empty()
        {
            contested.insert(id.trim().to_owned(), evidence.trim().to_owned());
            continue;
        }
        kept.push(line);
    }
    (kept.join("\n"), contested)
}

/// Records what the author contested on this round, replacing what it contested before.
pub(crate) fn record_contests(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    contested: &BTreeMap<String, String>,
    now: &str,
) -> Result<(), Error> {
    ensure_state(db, execution_id, agent_id, now)?;
    db.execute(
        "UPDATE pipeline_node_loops SET contested_json=?3, updated_at=?4
          WHERE execution_id=?1 AND agent_id=?2",
        params![
            execution_id,
            agent_id,
            (!contested.is_empty())
                .then(|| json(contested))
                .transpose()?,
            now
        ],
    )?;
    Ok(())
}

/// The author's contested findings, when every blocking finding of the reviewer's verdict is one
/// of them: the disagreement goes to the developer with both sides instead of spending a round
/// (`N299`). `None` when at least one blocking finding is not contested.
pub(crate) fn contested_disagreement(
    db: &Connection,
    execution_id: &str,
    author: &str,
    blocking: &[(String, String)],
) -> Result<Option<String>, Error> {
    if blocking.is_empty() {
        return Ok(None);
    }
    let text: Option<String> = db
        .query_row(
            "SELECT contested_json FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
            params![execution_id, author],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let contested: BTreeMap<String, String> = text
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    if blocking.iter().any(|(id, _)| !contested.contains_key(id)) {
        return Ok(None);
    }
    let sides = blocking
        .iter()
        .map(|(id, message)| {
            format!(
                "`{id}`: the reviewer says \"{message}\"; `{author}` contests: \"{}\"",
                contested.get(id).map_or("", String::as_str)
            )
        })
        .collect::<Vec<_>>()
        .join(" | ");
    Ok(Some(format!(
        "`{author}` contested every blocking finding; the developer decides: {sides}"
    )))
}

/// Inserts the next run of an agent as the same work again (no new excerpt), keeping the round
/// its latest run repeated, if any.
fn repeat_run(db: &Connection, execution_id: &str, agent_id: &str, now: &str) -> Result<(), Error> {
    let nodes = latest_nodes(db, execution_id)?;
    let node = nodes
        .get(agent_id)
        .ok_or_else(|| Error::Runtime(format!("`{agent_id}` has no run to repeat.")))?;
    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index, agent_version,
             agent_json, status, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'waiting', ?7)",
        params![
            id,
            execution_id,
            agent_id,
            node.run_index + 1,
            node.agent_version,
            node.agent_json,
            now
        ],
    )?;
    inherit_round(db, &node.id, &id, now)
}

/// The execution goes on unless another agent still waits for the developer or a creation budget
/// pause is still open.
fn resume_unless_waiting(db: &Connection, execution_id: &str, now: &str) -> Result<(), Error> {
    db.execute(
        "UPDATE forge_creations SET pause_reason=NULL, updated_at=?2
          WHERE execution_id=?1 AND pause_reason IS NOT NULL AND pause_reason<>'budget'",
        params![execution_id, now],
    )?;
    db.execute(
        "UPDATE pipeline_executions SET status='running', updated_at=?2
          WHERE id=?1 AND status='paused'
            AND NOT EXISTS(SELECT 1 FROM pipeline_node_loops
                            WHERE execution_id=?1 AND state='exhausted')
            AND NOT EXISTS(SELECT 1 FROM forge_creations
                            WHERE execution_id=?1 AND pause_reason='budget')",
        params![execution_id, now],
    )?;
    Ok(())
}

/// Marks the loop of a block that delivered and passed every check.
pub(crate) fn mark_passed(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "UPDATE pipeline_node_loops SET state='passed', updated_at=?3
          WHERE execution_id=?1 AND agent_id=?2 AND state <> 'passed'",
        params![execution_id, agent_id, now],
    )?;
    Ok(())
}

impl PersistenceService {
    /// The project's workspace folder, for resolving how the file system spells a path.
    pub(crate) fn project_workspace_root(&self, project_id: &str) -> Option<std::path::PathBuf> {
        self.connection()
            .ok()?
            .query_row(
                "SELECT workspace_path FROM projects WHERE id=?1",
                [project_id],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .map(std::path::PathBuf::from)
    }

    /// The loop of every agent of an execution, for the canvas badge and the Logs runs.
    pub fn pipeline_loops(&self, execution_id: &str) -> Result<Vec<LoopStateView>, Error> {
        let db = self.connection()?;
        let file_json: String = db.query_row(
            "SELECT definition_json FROM pipeline_executions WHERE id=?1",
            [execution_id],
            |row| row.get(0),
        )?;
        let file: PipelineFileV1 =
            serde_json::from_str(&file_json).map_err(|error| Error::Runtime(error.to_string()))?;
        let nodes = latest_nodes(&db, execution_id)?;
        let mut views = Vec::new();
        for block in &file.agents {
            let id = block.id.as_str();
            let row: Option<LoopRow> = db
                .query_row(
                    "SELECT state, auto_rounds_used, manual_rounds_used, last_trigger, last_digest_json,
                            exhausted_reason
                       FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
                    params![execution_id, id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
                )
                .optional()?;
            let (state, auto, manual, trigger, digest, reason) =
                row.unwrap_or_else(|| ("idle".into(), 0, 0, None, None, None));
            let max_auto = active_loop(block).map_or(0, |config| u32::from(config.max_auto_rounds));
            views.push(LoopStateView {
                agent_id: id.to_owned(),
                state,
                auto_rounds_used: auto,
                manual_rounds_used: manual,
                run_index: nodes.get(id).map_or(1, |node| node.run_index),
                runs_max: 1 + max_auto + manual,
                last_trigger: trigger,
                last_digest: digest.and_then(|text| serde_json::from_str(&text).ok()),
                exhausted_reason: reason,
            });
        }
        Ok(views)
    }

    /// The developer's answer to an exhausted loop (`N218`): one more round, approve an edited
    /// result, or stop. A repeated command id changes nothing and returns the first outcome.
    pub fn resolve_loop_exhausted(
        &self,
        execution_id: &str,
        agent_id: &str,
        action: LoopExhaustedAction,
        command_id: &str,
        approved_output: Option<String>,
    ) -> Result<LoopActionOutcome, Error> {
        if command_id.trim().is_empty() {
            return Err(Error::Validation("A command id is required.".into()));
        }
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (outcome, processes) = self.resolve_loop_exhausted_in(
            &tx,
            execution_id,
            agent_id,
            action,
            command_id,
            approved_output,
            None,
            &now,
        )?;
        tx.commit()?;
        self.cancel_node_processes(&processes);
        if matches!(outcome, LoopActionOutcome::Applied) {
            self.runtime_control.wakeup.notify_waiters();
        }
        Ok(outcome)
    }

    /// Atomic transaction body for `resolve_loop_exhausted`, shared with
    /// `proceed_creation_plan_with_warnings` (`H5`, `I37`) so `command_id` idempotency, trigger
    /// checks, and state mutations never split across transactions.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resolve_loop_exhausted_in(
        &self,
        tx: &Connection,
        execution_id: &str,
        agent_id: &str,
        action: LoopExhaustedAction,
        command_id: &str,
        approved_output: Option<String>,
        require_trigger: Option<&str>,
        now: &str,
    ) -> Result<(LoopActionOutcome, Vec<String>), Error> {
        let first: Option<String> = tx
            .query_row(
                "SELECT outcome FROM pipeline_loop_actions WHERE command_id=?1",
                [command_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(first_outcome) = first {
            return Ok((LoopActionOutcome::Duplicate { first_outcome }, Vec::new()));
        }
        let loop_row: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT state, last_trigger FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
                params![execution_id, agent_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((state, last_trigger)) = loop_row else {
            return Ok((
                LoopActionOutcome::Refused {
                    reason: "This agent is not waiting for a decision.".into(),
                },
                Vec::new(),
            ));
        };
        if state != "exhausted" {
            return Ok((
                LoopActionOutcome::Refused {
                    reason: "This agent is not waiting for a decision.".into(),
                },
                Vec::new(),
            ));
        }
        if let Some(expected) = require_trigger
            && last_trigger.as_deref() != Some(expected)
        {
            return Ok((
                LoopActionOutcome::Refused {
                    reason: "Cannot proceed with warnings over a host critical or contract failure; fix the plan or ask for one more round.".into(),
                },
                Vec::new(),
            ));
        }
        if !matches!(
            execution_status(tx, execution_id)?,
            ExecutionStatus::Paused | ExecutionStatus::Running
        ) {
            return Ok((
                LoopActionOutcome::Refused {
                    reason: "This execution has ended.".into(),
                },
                Vec::new(),
            ));
        }
        let action_db = match action {
            LoopExhaustedAction::MoreRound => "more_round",
            LoopExhaustedAction::EditAndApprove => "edit_and_approve",
            LoopExhaustedAction::Stop => "stop",
        };
        let mut processes = Vec::new();
        match action {
            LoopExhaustedAction::MoreRound => {
                let (trigger, digest): (Option<String>, Option<String>) = tx.query_row(
                    "SELECT last_trigger, last_digest_json
                       FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
                    params![execution_id, agent_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                let digest: Option<LoopFailureDigestV1> =
                    digest.and_then(|text| serde_json::from_str(&text).ok());
                match digest {
                    Some(digest) => {
                        let trigger = match trigger.as_deref() {
                            Some("invalid_artifact") => LoopTrigger::InvalidArtifact,
                            Some("reviewer_rejected") => LoopTrigger::ReviewerRejected,
                            _ => LoopTrigger::HostCheckFailed,
                        };
                        insert_round(tx, execution_id, agent_id, trigger, &digest, true, now)?;
                    }
                    // A developer pause (CLI failure, time limit): the same run again, keeping
                    // the round it repeats, if any.
                    None => {
                        repeat_run(tx, execution_id, agent_id, now)?;
                        if trigger.as_deref() == Some("time_limit") {
                            // The developer grants this run a fresh time allowance (`N43`).
                            tx.execute(
                                "UPDATE pipeline_node_loops SET elapsed_ms=0
                                  WHERE execution_id=?1 AND agent_id=?2",
                                params![execution_id, agent_id],
                            )?;
                        }
                    }
                }
                tx.execute(
                    "UPDATE pipeline_node_loops
                        SET state='round_scheduled', manual_rounds_used=manual_rounds_used+1,
                            exhausted_reason=NULL, contested_json=NULL, updated_at=?3
                      WHERE execution_id=?1 AND agent_id=?2",
                    params![execution_id, agent_id, now],
                )?;
                resume_unless_waiting(tx, execution_id, now)?;
            }
            LoopExhaustedAction::EditAndApprove => {
                let output = approved_output
                    .filter(|text| !text.trim().is_empty())
                    .ok_or_else(|| {
                        Error::Validation("Approving needs the edited result.".into())
                    })?;
                let output = crate::llm::adapter::sanitize_model_text(&output)
                    .map_err(|error| Error::Validation(error.to_string()))?;
                let nodes = latest_nodes(tx, execution_id)?;
                let node = nodes
                    .get(agent_id)
                    .ok_or_else(|| Error::Runtime("The agent has no run.".into()))?;
                let (pipeline_id, file_json): (String, String) = tx.query_row(
                    "SELECT pipeline_id, definition_json FROM pipeline_executions WHERE id=?1",
                    [execution_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                let is_create_feature =
                    pipeline_id == crate::persistence_service::pipeline_defaults::CREATE_FEATURE;
                if is_create_feature
                    && tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM forge_rupture_runs WHERE run_id=?1)",
                        [&node.id],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    return Ok((LoopActionOutcome::Refused{reason:"Retry or stop the comparison. Its result cannot replace the original assessment or plan.".into()},Vec::new()));
                }
                let (final_output, plan_was_edited) = if is_create_feature {
                    match self.settle_edited_creation_in(
                        tx,
                        execution_id,
                        agent_id,
                        &node.id,
                        &output,
                        now,
                    ) {
                        Ok(result) => result,
                        Err(Error::Validation(reason)) => {
                            return Ok((LoopActionOutcome::Refused { reason }, Vec::new()));
                        }
                        Err(other) => return Err(other),
                    }
                } else {
                    (output, true)
                };
                // M1: preserve original `finished_at` so developer checkpoint wait time is never
                // billed against the 45-minute agent runtime budget (`N255`).
                tx.execute(
                    "DELETE FROM pipeline_artifacts WHERE node_run_id=?1",
                    [&node.id],
                )?;
                tx.execute(
                    "UPDATE pipeline_node_runs SET status='completed', output_text=?2,
                            error='Approved by the developer after an edit.',
                            finished_at=COALESCE(finished_at, ?3)
                      WHERE id=?1",
                    params![node.id, final_output, now],
                )?;
                let file: PipelineFileV1 = serde_json::from_str(&file_json)
                    .map_err(|error| Error::Runtime(error.to_string()))?;
                let format = if is_create_feature {
                    "json"
                } else {
                    "markdown"
                };

                // C1: If the edited agent is itself a reviewer (`ReviewerReturnsToAuthor`), apply
                // its edited verdict: a rejecting review routes the author back (without handing
                // off downstream), while a passing review hands off and opens the author's
                // mandatory `AgentReview` checkpoint (K1).
                let reviewer_target = reviewed_author(&file, agent_id).and_then(|author| {
                    file.agents
                        .iter()
                        .find(|block| block.id.as_str() == author)
                        .filter(|author_block| {
                            active_loop(author_block)
                                .is_some_and(|config| config.triggers.reviewer_rejected)
                        })
                });
                let mut reviewer_rejected_author = false;
                if let Some(author_block) = reviewer_target {
                    let rejection_opinion = if is_create_feature
                        && agent_id == crate::persistence_service::pipeline_defaults::PRUMO
                    {
                        match serde_json::from_str::<ikore_contracts::forge::PlanReviewV1>(
                            &final_output,
                        ) {
                            Ok(review) if review.has_problems() => Some(review.problem_opinion()),
                            Ok(_) => None,
                            Err(error) => {
                                return Ok((
                                    LoopActionOutcome::Refused {
                                        reason: format!(
                                            "Edited Prumo review is not valid PlanReviewV1: {error}"
                                        ),
                                    },
                                    Vec::new(),
                                ));
                            }
                        }
                    } else {
                        match ikore_contracts::custom_pipeline::parse_verdict(&final_output) {
                            Ok(verdict)
                                if verdict.verdict
                                    == ikore_contracts::custom_pipeline::Verdict::Reject =>
                            {
                                Some(
                                    std::iter::once(verdict.summary)
                                        .chain(verdict.findings.into_iter().map(|finding| {
                                            format!("- {}: {}", finding.id, finding.message)
                                        }))
                                        .collect::<Vec<_>>()
                                        .join("\n"),
                                )
                            }
                            Ok(_) => None,
                            Err(error) => {
                                return Ok((
                                    LoopActionOutcome::Refused {
                                        reason: format!(
                                            "Edited reviewer output is not a valid verdict: {error}"
                                        ),
                                    },
                                    Vec::new(),
                                ));
                            }
                        }
                    };
                    if let Some(opinion) = rejection_opinion {
                        reviewer_rejected_author = true;
                        let decision = schedule_round_in(
                            tx,
                            execution_id,
                            author_block,
                            LoopTrigger::ReviewerRejected,
                            &crate::pipeline_files::digest::from_reviewer(&opinion),
                            now,
                        )?;
                        if matches!(decision, RoundDecision::Exhausted) {
                            tx.execute(
                                "UPDATE forge_creations SET pause_reason='loop_exhausted', updated_at=?2
                                  WHERE execution_id=?1 AND step NOT IN ('done', 'archived', 'stopped')",
                                params![execution_id, now],
                            )?;
                        }
                        tx.execute(
                            "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index,
                                 agent_version, agent_json, status, created_at)
                             VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'waiting', ?7)",
                            params![
                                Uuid::new_v4().to_string(),
                                execution_id,
                                node.agent_id,
                                node.run_index + 1,
                                node.agent_version,
                                node.agent_json,
                                now
                            ],
                        )?;
                    } else if author_block.checkpoint.is_some() {
                        let author_output: Option<String> = tx
                            .query_row(
                                "SELECT output_text FROM pipeline_node_runs
                                  WHERE execution_id=?1 AND agent_id=?2 AND status='completed'
                                  ORDER BY run_index DESC LIMIT 1",
                                params![execution_id, author_block.id.as_str()],
                                |row| row.get(0),
                            )
                            .optional()?
                            .flatten();
                        super::pipeline_checkpoints::create_checkpoint_in(
                            tx,
                            execution_id,
                            author_block,
                            super::pipeline_checkpoints::CheckpointKind::AgentReview,
                            author_output.as_deref(),
                            None,
                            None,
                            now,
                        )?;
                    }
                }

                if !reviewer_rejected_author {
                    for link in file.links.iter().filter(|link| {
                        link.kind == LinkKind::Forward && link.from.as_str() == agent_id
                    }) {
                        tx.execute(
                            "INSERT INTO pipeline_artifacts(id, execution_id, node_run_id, producer_agent,
                                 recipient_agent, artifact_type, format, content, created_at)
                             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                            params![
                                Uuid::new_v4().to_string(),
                                execution_id,
                                node.id,
                                agent_id,
                                link.to.as_str(),
                                link.artifact,
                                format,
                                final_output,
                                now
                            ],
                        )?;
                    }
                }

                let settled_review = last_trigger.as_deref() == Some("reviewer_rejected");
                let skip_reviewer_on_edit = settled_review
                    && !(is_create_feature
                        && agent_id == crate::persistence_service::pipeline_defaults::COMPASS
                        && plan_was_edited);
                if skip_reviewer_on_edit {
                    // The developer settled a reviewer's rejection without changing the Plan
                    // ("Proceed with warnings" / non-CreateFeature `EditAndApprove`): skip
                    // re-running the reviewer and carry its latest validated review forward.
                    for reviewer in file.links.iter().filter(|link| {
                        link.kind == LinkKind::ReviewerReturnsToAuthor
                            && link.to.as_str() == agent_id
                    }) {
                        let waiting_reviewer_run: Option<String> = tx
                            .query_row(
                                "SELECT id FROM pipeline_node_runs
                                  WHERE execution_id=?1 AND agent_id=?2 AND status='waiting'
                                  ORDER BY run_index DESC LIMIT 1",
                                params![execution_id, reviewer.from.as_str()],
                                |row| row.get(0),
                            )
                            .optional()?;
                        tx.execute(
                            "UPDATE pipeline_node_runs
                                SET status='completed', finished_at=COALESCE(finished_at, ?3),
                                    output_text='Not reviewed: the developer approved the result.'
                              WHERE execution_id=?1 AND agent_id=?2 AND status='waiting'",
                            params![execution_id, reviewer.from.as_str(), now],
                        )?;
                        if let Some(waiting_id) = waiting_reviewer_run {
                            let prior_review: Option<String> = tx
                                .query_row(
                                    "SELECT output_text FROM pipeline_node_runs
                                      WHERE execution_id=?1 AND agent_id=?2 AND status='completed'
                                        AND id<>?3 AND output_text IS NOT NULL
                                      ORDER BY run_index DESC LIMIT 1",
                                    params![execution_id, reviewer.from.as_str(), waiting_id],
                                    |row| row.get(0),
                                )
                                .optional()?
                                .flatten();
                            if let Some(review_text) = prior_review {
                                for out_link in file.links.iter().filter(|link| {
                                    link.kind == LinkKind::Forward && link.from == reviewer.from
                                }) {
                                    tx.execute(
                                        "INSERT INTO pipeline_artifacts(id, execution_id, node_run_id,
                                             producer_agent, recipient_agent, artifact_type, format,
                                             content, created_at)
                                         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                                        params![
                                            Uuid::new_v4().to_string(),
                                            execution_id,
                                            waiting_id,
                                            reviewer.from.as_str(),
                                            out_link.to.as_str(),
                                            out_link.artifact,
                                            format,
                                            review_text,
                                            now
                                        ],
                                    )?;
                                }
                            }
                        }
                    }
                    // In Create feature, "Proceed with warnings" after Prumo exhaustion opens the
                    // Plan checkpoint (`K1`) so the developer still reviews the Plan cards with
                    // Prumo's warnings before Sextant runs (never bypassing K1, M6 or approval).
                    if is_create_feature
                        && agent_id == crate::persistence_service::pipeline_defaults::COMPASS
                        && let Some(block) = file.agents.iter().find(|block| {
                            block.id.as_str() == agent_id && block.checkpoint.is_some()
                        })
                    {
                        super::pipeline_checkpoints::create_checkpoint_in(
                            tx,
                            execution_id,
                            block,
                            super::pipeline_checkpoints::CheckpointKind::AgentReview,
                            Some(&final_output),
                            None,
                            None,
                            now,
                        )?;
                    }
                } else if is_create_feature
                    && agent_id == crate::persistence_service::pipeline_defaults::COMPASS
                    && settled_review
                    && plan_was_edited
                {
                    // M2: the developer edited the Plan into a NEW version after Prumo rejection:
                    // reset Prumo's loop budget and let Prumo's waiting run review the new Plan
                    // before K1 opens (never attach stale Plan v(N-1)'s rejection to Plan vN).
                    for reviewer in file.links.iter().filter(|link| {
                        link.kind == LinkKind::ReviewerReturnsToAuthor
                            && link.to.as_str() == agent_id
                    }) {
                        tx.execute(
                            "DELETE FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
                            params![execution_id, reviewer.from.as_str()],
                        )?;
                    }
                }

                // C4: In Create feature, `EditAndApprove` on Sextant still opens Sextant's
                // mandatory `AgentReview` checkpoint (K2) before `settle_execution` so the
                // developer explicitly approves through `approve_feature_creation` (checking M6,
                // flagged assumptions, and flagged I9 checklist items).
                if is_create_feature
                    && agent_id == crate::persistence_service::pipeline_defaults::SEXTANT
                    && let Some(block) = file
                        .agents
                        .iter()
                        .find(|block| block.id.as_str() == agent_id && block.checkpoint.is_some())
                {
                    super::pipeline_checkpoints::create_checkpoint_in(
                        tx,
                        execution_id,
                        block,
                        super::pipeline_checkpoints::CheckpointKind::AgentReview,
                        Some(&final_output),
                        None,
                        None,
                        now,
                    )?;
                }

                tx.execute(
                    "UPDATE pipeline_node_loops
                        SET state='passed', exhausted_reason=NULL, contested_json=NULL, updated_at=?3
                      WHERE execution_id=?1 AND agent_id=?2",
                    params![execution_id, agent_id, now],
                )?;
                resume_unless_waiting(tx, execution_id, now)?;
            }
            LoopExhaustedAction::Stop => {
                processes = super::pipeline_engine::stop_execution_in(
                    tx,
                    execution_id,
                    ExecutionStatus::Cancelled,
                    Some("The developer stopped this execution after the return rounds."),
                    now,
                )?;
                tx.execute(
                    "UPDATE pipeline_node_loops SET state='stopped', updated_at=?3
                      WHERE execution_id=?1 AND agent_id=?2",
                    params![execution_id, agent_id, now],
                )?;
            }
        }
        super::pipeline_checkpoints::settle_loop_checkpoint_in(
            tx,
            execution_id,
            agent_id,
            match action {
                LoopExhaustedAction::MoreRound => "adjust",
                LoopExhaustedAction::EditAndApprove => "edit_and_approve",
                LoopExhaustedAction::Stop => "stop",
            },
            now,
        )?;
        tx.execute(
            "INSERT INTO pipeline_loop_actions(command_id, execution_id, agent_id, action, outcome, applied_at)
             VALUES(?1, ?2, ?3, ?4, 'applied', ?5)",
            params![command_id, execution_id, agent_id, action_db, now],
        )?;
        super::pipeline_engine::settle_execution(tx, execution_id, now)?;
        Ok((LoopActionOutcome::Applied, processes))
    }
}

#[cfg(test)]
#[path = "loops_tests.rs"]
mod tests;
