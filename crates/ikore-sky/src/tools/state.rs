//! Live state of each Sky step, keyed by execution: query budget, prepared proposals, replay
//! entries, and the `F8` counts saved with a pause (`E3`, `E8`, `FD2`, `4-Q53`–`4-Q55`).
//!
//! The store is shared by the host's token registry and the tool functions, so a debit made
//! through one is seen by the other. Every operation holds the store lock for its whole
//! read-modify-write, which makes concurrent calls of the same step share one balance.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    ExecutionId, ProposeConstellationRequest, ProposeStarItem, QueryBudget, ToolErrorCode,
    ToolErrorEnvelope,
};
use crate::coordinates::{
    FpAttemptRecord, discard_fp_attempts, export_fp_attempts, import_fp_attempts,
};
use crate::observatory::{ConstellationId, StarId};
use crate::search::SearchBudget;

/// Replay entries kept per step; the oldest one leaves first (`4-Q55`).
pub const REPLAY_CAPACITY: usize = 64;

/// What the host knows about a step when it opens it (`4-Q52`, `4-Q54`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRegistration {
    pub execution_id: ExecutionId,
    pub project_id: String,
    /// Projects the step may search besides its own; the own project is always readable.
    pub readable_projects: BTreeSet<String>,
    pub query_limit: u32,
    pub proposal_limit: u32,
    /// The pulsation the step belongs to, recorded on the Stars it publishes (`OF-R13`).
    pub pulse_id: Option<String>,
}

impl StepRegistration {
    /// A step that reads only its own project (`4-Q52`).
    pub fn own_project(
        execution_id: ExecutionId,
        project_id: impl Into<String>,
        query_limit: u32,
        proposal_limit: u32,
    ) -> Self {
        Self {
            execution_id,
            project_id: project_id.into(),
            readable_projects: BTreeSet::new(),
            query_limit,
            proposal_limit,
            pulse_id: None,
        }
    }
}

/// The tool a prepared proposal belongs to; keys live in one namespace per tool (`ST-R14`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalTool {
    ProposeStars,
    ProposeConstellation,
}

/// A proposal admitted during the step and published when the stage ends (`ST-R08`, `ST-R14`–`ST-R16`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum PreparedProposal {
    ProposeStars {
        key: String,
        item: ProposeStarItem,
        star_id: StarId,
        /// Digest of the item as last admitted, to tell a replay from a correction.
        digest: String,
    },
    ProposeConstellation {
        key: String,
        request: ProposeConstellationRequest,
        constellation: ConstellationId,
        digest: String,
    },
}

impl PreparedProposal {
    pub fn tool(&self) -> ProposalTool {
        match self {
            Self::ProposeStars { .. } => ProposalTool::ProposeStars,
            Self::ProposeConstellation { .. } => ProposalTool::ProposeConstellation,
        }
    }

    pub fn key(&self) -> &str {
        match self {
            Self::ProposeStars { key, .. } | Self::ProposeConstellation { key, .. } => key,
        }
    }

    pub fn digest(&self) -> &str {
        match self {
            Self::ProposeStars { digest, .. } | Self::ProposeConstellation { digest, .. } => digest,
        }
    }
}

/// A delivered result kept for re-delivery of the same transport call (`ST-R04`, `4-Q53`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayEntry {
    pub call_key: String,
    pub arguments_digest: String,
    pub response_json: String,
}

/// Everything a paused step needs to resume; never the token (`FD2`, `4-Q55`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepStateSnapshot {
    pub execution_id: ExecutionId,
    pub project_id: String,
    #[serde(default)]
    pub pulse_id: Option<String>,
    pub readable_projects: Vec<String>,
    pub queries_used: u32,
    pub query_limit: u32,
    pub proposal_limit: u32,
    pub proposals: Vec<PreparedProposal>,
    pub replay: Vec<ReplayEntry>,
    pub fp_attempts: Vec<FpAttemptRecord>,
}

#[derive(Debug)]
struct StepState {
    project_id: String,
    pulse_id: Option<String>,
    readable_projects: BTreeSet<String>,
    budget: QueryBudget,
    proposal_limit: u32,
    proposals: BTreeMap<(ProposalTool, String), PreparedProposal>,
    replay: VecDeque<ReplayEntry>,
}

/// Shared, clonable handle to the live step states of a host (`E3`).
#[derive(Debug, Clone, Default)]
pub struct StepStateStore {
    inner: Arc<Mutex<HashMap<ExecutionId, StepState>>>,
}

fn invalid_execution() -> ToolErrorEnvelope {
    ToolErrorEnvelope::of(ToolErrorCode::InvalidExecution)
}

/// SHA-256 of the canonical JSON of `value` (object keys sorted), the replay identity of arguments.
pub fn canonical_digest<T: Serialize>(value: &T) -> String {
    let canonical = serde_json::to_value(value)
        .and_then(|value| serde_json::to_string(&value))
        .unwrap_or_default();
    let digest = Sha256::digest(canonical.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl StepStateStore {
    fn lock(&self) -> MutexGuard<'_, HashMap<ExecutionId, StepState>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with_step<R>(
        &self,
        execution_id: &ExecutionId,
        apply: impl FnOnce(&mut StepState) -> R,
    ) -> Result<R, ToolErrorEnvelope> {
        let mut steps = self.lock();
        let step = steps.get_mut(execution_id).ok_or_else(invalid_execution)?;
        Ok(apply(step))
    }

    /// Opens a step, or keeps the live state of a step already open for the same project
    /// (a new CLI invocation of the same step, `4-Q54`). A step id bound to another project
    /// is refused with `invalid_execution`.
    pub fn open_step(&self, registration: StepRegistration) -> Result<(), ToolErrorEnvelope> {
        let mut steps = self.lock();
        if let Some(step) = steps.get_mut(&registration.execution_id) {
            if step.project_id != registration.project_id {
                return Err(invalid_execution());
            }
            step.readable_projects = registration.readable_projects;
            step.pulse_id = registration.pulse_id;
            step.budget.set_limit(registration.query_limit);
            step.proposal_limit = registration.proposal_limit;
            return Ok(());
        }
        steps.insert(
            registration.execution_id,
            StepState {
                project_id: registration.project_id,
                pulse_id: registration.pulse_id,
                readable_projects: registration.readable_projects,
                budget: QueryBudget::new(registration.query_limit),
                proposal_limit: registration.proposal_limit,
                proposals: BTreeMap::new(),
                replay: VecDeque::new(),
            },
        );
        Ok(())
    }

    pub fn is_open(&self, execution_id: &ExecutionId) -> bool {
        self.lock().contains_key(execution_id)
    }

    /// The project of an open step.
    pub fn project_of(&self, execution_id: &ExecutionId) -> Result<String, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| step.project_id.clone())
    }

    /// Whether the step may read `project_id`: its own project or one the host granted (`FD1`, `4-Q52`).
    pub fn may_read_project(
        &self,
        execution_id: &ExecutionId,
        project_id: &str,
    ) -> Result<bool, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            step.project_id == project_id || step.readable_projects.contains(project_id)
        })
    }

    /// The current balance under the policy limit in force, without debiting (`ST-R04`, `ST-R10`).
    pub fn budget(
        &self,
        execution_id: &ExecutionId,
        policy_limit: u32,
    ) -> Result<SearchBudget, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            step.budget.set_limit(policy_limit);
            SearchBudget {
                used: step.budget.used(),
                limit: step.budget.limit(),
            }
        })
    }

    /// Debits `count` queries atomically or refuses the whole batch with `budget_exhausted`;
    /// returns the balance after the debit (`ST-R04`).
    pub fn reserve_queries(
        &self,
        execution_id: &ExecutionId,
        count: u32,
        policy_limit: u32,
    ) -> Result<SearchBudget, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            step.budget.set_limit(policy_limit);
            step.budget.try_debit(count).map(|()| SearchBudget {
                used: step.budget.used(),
                limit: step.budget.limit(),
            })
        })?
    }

    /// Gives back queries whose call failed before delivering a result (`ST-R04`).
    pub fn refund_queries(
        &self,
        execution_id: &ExecutionId,
        count: u32,
    ) -> Result<(), ToolErrorEnvelope> {
        self.with_step(execution_id, |step| step.budget.refund(count))
    }

    /// Remaining queries under the last limit the step saw.
    pub fn remaining_queries(&self, execution_id: &ExecutionId) -> Result<u32, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| step.budget.remaining())
    }

    /// The delivered result of the same transport call. The same key with other arguments is
    /// refused with `mismatch` and never debits (`ST-R04`, `4-Q53`).
    pub fn replay(
        &self,
        execution_id: &ExecutionId,
        call_key: &str,
        arguments_digest: &str,
        mismatch: ToolErrorCode,
    ) -> Result<Option<String>, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            match step.replay.iter().find(|entry| entry.call_key == call_key) {
                None => Ok(None),
                Some(entry) if entry.arguments_digest == arguments_digest => {
                    Ok(Some(entry.response_json.clone()))
                }
                Some(_) => Err(ToolErrorEnvelope::of(mismatch)),
            }
        })?
    }

    /// Keeps a delivered result for re-delivery, dropping the oldest past [`REPLAY_CAPACITY`].
    pub fn record_replay(
        &self,
        execution_id: &ExecutionId,
        entry: ReplayEntry,
    ) -> Result<(), ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            step.replay.retain(|kept| kept.call_key != entry.call_key);
            step.replay.push_back(entry);
            while step.replay.len() > REPLAY_CAPACITY {
                step.replay.pop_front();
            }
        })
    }

    /// The query limit the step last saw (`ST-R04`).
    pub fn query_limit(&self, execution_id: &ExecutionId) -> Result<u32, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| step.budget.limit())
    }

    /// The kept response of `call_key`, whatever its arguments (`E3`).
    pub fn replayed_response(
        &self,
        execution_id: &ExecutionId,
        call_key: &str,
    ) -> Result<Option<String>, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            step.replay
                .iter()
                .find(|entry| entry.call_key == call_key)
                .map(|entry| entry.response_json.clone())
        })
    }

    /// The pulsation recorded on the Stars the step publishes.
    pub fn pulse_of(
        &self,
        execution_id: &ExecutionId,
    ) -> Result<Option<String>, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| step.pulse_id.clone())
    }

    /// The proposal limit of the step (`ST-R08`).
    pub fn proposal_limit(&self, execution_id: &ExecutionId) -> Result<u32, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| step.proposal_limit)
    }

    /// Prepared proposals of the step, ordered by tool and key.
    pub fn prepared(
        &self,
        execution_id: &ExecutionId,
    ) -> Result<Vec<PreparedProposal>, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            step.proposals.values().cloned().collect()
        })
    }

    /// The prepared proposal of `key` in `tool`, if any.
    pub fn find_prepared(
        &self,
        execution_id: &ExecutionId,
        tool: ProposalTool,
        key: &str,
    ) -> Result<Option<PreparedProposal>, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            step.proposals.get(&(tool, key.to_owned())).cloned()
        })
    }

    /// Admits a batch of proposals as a whole: refuses it with `proposal_limit_exceeded` when the
    /// distinct keys of the step would pass `limit`, otherwise stores every item (`ST-R08`, `ST-R14`).
    pub fn prepare_all(
        &self,
        execution_id: &ExecutionId,
        limit: u32,
        items: Vec<PreparedProposal>,
    ) -> Result<(), ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            let new_keys: BTreeSet<(ProposalTool, String)> = items
                .iter()
                .map(|item| (item.tool(), item.key().to_owned()))
                .filter(|key| !step.proposals.contains_key(key))
                .collect();
            let total = step.proposals.len() + new_keys.len();
            if total > limit as usize {
                return Err(ToolErrorEnvelope::of(ToolErrorCode::ProposalLimitExceeded));
            }
            for item in items {
                step.proposals
                    .insert((item.tool(), item.key().to_owned()), item);
            }
            Ok(())
        })?
    }

    /// Whether `count_new` more distinct keys fit under `limit` (`ST-R08`).
    pub fn fits_new_keys(
        &self,
        execution_id: &ExecutionId,
        tool: ProposalTool,
        keys: &[String],
        limit: u32,
    ) -> Result<bool, ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            let new: BTreeSet<&String> = keys
                .iter()
                .filter(|key| !step.proposals.contains_key(&(tool, (*key).clone())))
                .collect();
            step.proposals.len() + new.len() <= limit as usize
        })
    }

    /// Drops prepared proposals by key, as after a cancelled or published stage.
    pub fn remove_prepared(
        &self,
        execution_id: &ExecutionId,
        tool: ProposalTool,
        key: &str,
    ) -> Result<(), ToolErrorEnvelope> {
        self.with_step(execution_id, |step| {
            step.proposals.remove(&(tool, key.to_owned()));
        })
    }

    /// The state to save with a pause; `None` when the step is not open (`FD2`).
    pub fn snapshot(&self, execution_id: &ExecutionId) -> Option<StepStateSnapshot> {
        let steps = self.lock();
        let step = steps.get(execution_id)?;
        Some(StepStateSnapshot {
            execution_id: execution_id.clone(),
            project_id: step.project_id.clone(),
            pulse_id: step.pulse_id.clone(),
            readable_projects: step.readable_projects.iter().cloned().collect(),
            queries_used: step.budget.used(),
            query_limit: step.budget.limit(),
            proposal_limit: step.proposal_limit,
            proposals: step.proposals.values().cloned().collect(),
            replay: step.replay.iter().cloned().collect(),
            fp_attempts: export_fp_attempts(&execution_id.0),
        })
    }

    /// Puts back a saved step, replacing any live state with the same id (`FD2`).
    pub fn restore(&self, snapshot: StepStateSnapshot) {
        import_fp_attempts(&snapshot.execution_id.0, &snapshot.fp_attempts);
        let mut replay: VecDeque<ReplayEntry> = snapshot.replay.into_iter().collect();
        while replay.len() > REPLAY_CAPACITY {
            replay.pop_front();
        }
        self.lock().insert(
            snapshot.execution_id,
            StepState {
                project_id: snapshot.project_id,
                pulse_id: snapshot.pulse_id,
                readable_projects: snapshot.readable_projects.into_iter().collect(),
                budget: QueryBudget::with_used(snapshot.queries_used, snapshot.query_limit),
                proposal_limit: snapshot.proposal_limit,
                proposals: snapshot
                    .proposals
                    .into_iter()
                    .map(|item| ((item.tool(), item.key().to_owned()), item))
                    .collect(),
                replay,
            },
        );
    }

    /// Drops everything of a step that ended or was cancelled, `F8` counts included (`E3`, `FD2`).
    pub fn discard(&self, execution_id: &ExecutionId) {
        self.lock().remove(execution_id);
        discard_fp_attempts(&execution_id.0);
    }

    /// Ids of the open steps of a project, for project close or delete (`E2`).
    pub fn steps_of_project(&self, project_id: &str) -> Vec<ExecutionId> {
        let mut ids: Vec<ExecutionId> = self
            .lock()
            .iter()
            .filter(|(_, step)| step.project_id == project_id)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort_by(|left, right| left.0.cmp(&right.0));
        ids
    }
}
