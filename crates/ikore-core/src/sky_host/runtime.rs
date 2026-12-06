//! Live per-`ExecutionId` token, budget, proposal, and replay registry (`E2`, `E3`, `FD2`, `4e`).
//!
//! The registry owns the execution tokens. It keeps only the SHA-256 of each token, never the
//! token itself, and shares the step states with the Sky tools through a [`StepStateStore`], so a
//! debit made over the IPC listener and one made by a tool call land on the same balance.
//!
//! A Sky execution is the real step of an agent (`FD2`, `4-Q54`): a resumed step keeps its
//! state and receives a new token; the old token stops working.

use std::collections::HashMap;
use std::fmt::Write as _;

use ikore_sky::tools::{
    DEFAULT_PROPOSAL_LIMIT, ExecutionId, PreparedProposal, ProposalTool, ProposeStarItem,
    ReplayEntry, StepRegistration, StepStateSnapshot, StepStateStore, TokenRevocationEvent,
    ToolErrorCode, ToolErrorEnvelope, canonical_digest, should_revoke_token,
};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Ephemeral 256-bit execution token issued by `AppCore` for one `ExecutionId` (`E2`, `ST-R10`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedExecutionToken {
    pub execution_id: ExecutionId,
    pub plaintext_token: String,
    pub branch_ref: String,
}

#[derive(Debug, Clone)]
struct TokenRecord {
    execution_id: ExecutionId,
    branch_ref: String,
}

/// Host registry isolating tokens, live query budgets, prepared proposals, and replay keys
/// strictly by `ExecutionId` (`E2`, `E3`, `E12`).
#[derive(Debug)]
pub struct ExecutionRegistry {
    states: StepStateStore,
    tokens: HashMap<[u8; 32], TokenRecord>,
}

impl Default for ExecutionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

fn invalid_execution() -> ToolErrorEnvelope {
    ToolErrorEnvelope::of(ToolErrorCode::InvalidExecution)
}

fn token_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// A fresh token from the operating system's generator, as 64 lowercase hex digits (`E2`).
fn generate_token() -> Zeroizing<String> {
    let mut raw = Zeroizing::new([0_u8; 32]);
    SystemRandom::new()
        .fill(&mut *raw)
        .expect("the operating system random generator is available");
    let mut hex = Zeroizing::new(String::with_capacity(64));
    for byte in raw.iter() {
        let _ = write!(&mut *hex, "{byte:02x}");
    }
    hex
}

impl ExecutionRegistry {
    /// Creates an empty per-execution registry (`E2`, `E3`).
    pub fn new() -> Self {
        Self::with_states(StepStateStore::default())
    }

    /// Creates a registry over step states shared with the Sky tool host (`E3`).
    pub fn with_states(states: StepStateStore) -> Self {
        Self {
            states,
            tokens: HashMap::new(),
        }
    }

    /// The step states this registry shares with the tools.
    pub fn states(&self) -> &StepStateStore {
        &self.states
    }

    /// Issues an ephemeral 256-bit token bound to `execution_id` and `branch_ref` with a live query budget (`E2`, `E3`).
    ///
    /// The step reads only its own project. A step already open keeps its state; any earlier
    /// token of the step is revoked, because each CLI invocation receives its own (`FD2`).
    pub fn issue_token(
        &mut self,
        execution_id: ExecutionId,
        branch_ref: &str,
        query_limit: u32,
    ) -> IssuedExecutionToken {
        let registration =
            StepRegistration::own_project(execution_id, "", query_limit, DEFAULT_PROPOSAL_LIMIT);
        self.issue_step_token(registration, branch_ref)
            .expect("a step without a project is never bound to another one")
    }

    /// Opens (or keeps) the step of `registration` and issues its token (`E2`, `4-Q54`).
    pub fn issue_step_token(
        &mut self,
        registration: StepRegistration,
        branch_ref: &str,
    ) -> Result<IssuedExecutionToken, ToolErrorEnvelope> {
        let execution_id = registration.execution_id.clone();
        self.states.open_step(registration)?;
        self.revoke_tokens_of(&execution_id);
        let token = generate_token();
        self.tokens.insert(
            token_hash(&token),
            TokenRecord {
                execution_id: execution_id.clone(),
                branch_ref: branch_ref.to_owned(),
            },
        );
        Ok(IssuedExecutionToken {
            execution_id,
            plaintext_token: token.to_string(),
            branch_ref: branch_ref.to_owned(),
        })
    }

    fn revoke_tokens_of(&mut self, execution_id: &ExecutionId) {
        self.tokens
            .retain(|_, record| &record.execution_id != execution_id);
    }

    /// Revokes every token bound to `branch_ref` whose step belongs to `project_id` (`E2`, `4-Q76`).
    ///
    /// Leaves tokens of other projects untouched and keeps read-only step state intact so the
    /// next Sky call receives `invalid_execution` and the step continues without Sky.
    pub fn revoke_branch_tokens_for_project(
        &mut self,
        project_id: &str,
        branch_ref: &str,
    ) -> Vec<ExecutionId> {
        let project_steps: std::collections::HashSet<ExecutionId> = self
            .states
            .steps_of_project(project_id)
            .into_iter()
            .collect();
        let mut revoked = Vec::new();
        self.tokens.retain(|_, record| {
            let should_drop =
                record.branch_ref == branch_ref && project_steps.contains(&record.execution_id);
            if should_drop && !revoked.contains(&record.execution_id) {
                revoked.push(record.execution_id.clone());
            }
            !should_drop
        });
        revoked
    }

    /// Applies a host lifecycle event according to `sky.mcp.revocation_policy` (`E2`, `ST-R10`).
    ///
    /// A host commit on the same branch keeps tokens of concurrent executions valid;
    /// ending or cancelling an execution revokes only that execution's token.
    pub fn apply_revocation_event(
        &mut self,
        event: TokenRevocationEvent,
        target_execution: Option<&ExecutionId>,
        branch_ref: Option<&str>,
    ) {
        if !should_revoke_token(event) {
            return;
        }
        match event {
            TokenRevocationEvent::ExecutionEnded
            | TokenRevocationEvent::ExecutionCancelled
            | TokenRevocationEvent::ProjectClosed
            | TokenRevocationEvent::ProjectDeleted => {
                if let Some(execution_id) = target_execution {
                    self.end_step(execution_id);
                }
            }
            TokenRevocationEvent::BranchSwitched => {
                if let Some(execution_id) = target_execution {
                    self.revoke_tokens_of(execution_id);
                }
                if let Some(branch) = branch_ref {
                    self.tokens.retain(|_, record| record.branch_ref != branch);
                }
            }
            TokenRevocationEvent::HostCommitSameBranch
            | TokenRevocationEvent::ExternalHeadAdvanceSameBranch => {}
        }
    }

    /// Ends a step: revokes its tokens and drops its state, `F8` counts included (`E3`, `FD2`).
    pub fn end_step(&mut self, execution_id: &ExecutionId) {
        self.revoke_tokens_of(execution_id);
        self.states.discard(execution_id);
    }

    /// Closes or deletes a project: every step of it ends (`E2`).
    pub fn end_project(&mut self, project_id: &str) {
        for execution_id in self.states.steps_of_project(project_id) {
            self.end_step(&execution_id);
        }
    }

    /// Pauses a step: revokes its tokens and hands back its state for the caller to save in the
    /// same transaction as the pause; the live state leaves memory (`FD2`, `4-Q55`).
    pub fn pause_step(&mut self, execution_id: &ExecutionId) -> Option<StepStateSnapshot> {
        self.revoke_tokens_of(execution_id);
        let snapshot = self.states.snapshot(execution_id)?;
        self.states.discard(execution_id);
        Some(snapshot)
    }

    /// Resumes a saved step with a new token; the token of the paused invocation stays dead (`FD2`).
    pub fn resume_step(
        &mut self,
        snapshot: StepStateSnapshot,
        branch_ref: &str,
    ) -> IssuedExecutionToken {
        let execution_id = snapshot.execution_id.clone();
        self.revoke_tokens_of(&execution_id);
        self.states.restore(snapshot);
        let token = generate_token();
        self.tokens.insert(
            token_hash(&token),
            TokenRecord {
                execution_id: execution_id.clone(),
                branch_ref: branch_ref.to_owned(),
            },
        );
        IssuedExecutionToken {
            execution_id,
            plaintext_token: token.to_string(),
            branch_ref: branch_ref.to_owned(),
        }
    }

    /// The step a presented token belongs to, as the listener handshake needs (`E2`).
    pub fn authenticate(&self, token: &str) -> Result<ExecutionId, ToolErrorEnvelope> {
        let record = self
            .tokens
            .get(&token_hash(token))
            .ok_or_else(invalid_execution)?;
        if !self.states.is_open(&record.execution_id) {
            return Err(invalid_execution());
        }
        Ok(record.execution_id.clone())
    }

    /// Verifies that `token` is currently valid for `execution_id` (`E2`, `E3`).
    pub fn authorize(
        &self,
        execution_id: &ExecutionId,
        token: &str,
    ) -> Result<(), ToolErrorEnvelope> {
        if &self.authenticate(token)? != execution_id {
            return Err(invalid_execution());
        }
        Ok(())
    }

    /// Authorizes `token` for `execution_id`, enforces per-execution replay idempotency on
    /// `call_id`, debits `query_count` from that execution's live budget, and returns the
    /// remaining balance (`E2`, `E3`, `ST-R04`).
    pub fn debit_search_query(
        &mut self,
        execution_id: &ExecutionId,
        token: &str,
        query_count: u32,
        call_id: &str,
        cached_response_json: &str,
    ) -> Result<u32, ToolErrorEnvelope> {
        self.authorize(execution_id, token)?;
        let digest = canonical_digest(&query_count);
        let limit = self.current_limit(execution_id)?;
        if self
            .states
            .replay(execution_id, call_id, &digest, ToolErrorCode::InvalidQuery)?
            .is_some()
        {
            return self.states.remaining_queries(execution_id);
        }
        self.states
            .reserve_queries(execution_id, query_count, limit)?;
        self.states.record_replay(
            execution_id,
            ReplayEntry {
                call_key: call_id.to_owned(),
                arguments_digest: digest,
                response_json: cached_response_json.to_owned(),
            },
        )?;
        self.states.remaining_queries(execution_id)
    }

    fn current_limit(&self, execution_id: &ExecutionId) -> Result<u32, ToolErrorEnvelope> {
        self.states.query_limit(execution_id)
    }

    /// Reads the live remaining query budget for `execution_id` (`E2`, `E3`).
    pub fn remaining_budget(&self, execution_id: &ExecutionId) -> Result<u32, ToolErrorEnvelope> {
        self.states.remaining_queries(execution_id)
    }

    /// Stages a validated proposal in memory isolated to `execution_id` (`E3`, `ST-R08`).
    ///
    /// Validation belongs to the `propose_stars` tool; the registry only keeps the item.
    pub fn stage_proposal(
        &mut self,
        execution_id: &ExecutionId,
        token: &str,
        proposal_key: &str,
        item: ProposeStarItem,
    ) -> Result<(), ToolErrorEnvelope> {
        self.authorize(execution_id, token)?;
        let star_id = match &item {
            ProposeStarItem::Upsert { id: Some(id), .. } | ProposeStarItem::Delete { id, .. } => {
                id.clone()
            }
            ProposeStarItem::Upsert { id: None, .. } => ikore_sky::observatory::issue_star_id(),
        };
        let limit = self.states.proposal_limit(execution_id)?;
        let digest = canonical_digest(&item);
        self.states.prepare_all(
            execution_id,
            limit,
            vec![PreparedProposal::ProposeStars {
                key: proposal_key.to_owned(),
                item,
                star_id,
                digest,
            }],
        )
    }

    /// Lists proposal keys staged exclusively for `execution_id` (`E3`, `ST-R08`).
    pub fn prepared_proposal_keys(
        &self,
        execution_id: &ExecutionId,
        token: &str,
    ) -> Result<Vec<String>, ToolErrorEnvelope> {
        self.authorize(execution_id, token)?;
        Ok(self
            .states
            .prepared(execution_id)?
            .iter()
            .filter(|item| item.tool() == ProposalTool::ProposeStars)
            .map(|item| item.key().to_owned())
            .collect())
    }

    /// Looks up a previously cached replay payload for `(execution_id, call_id)` (`E3`, `ST-R04`).
    pub fn lookup_replay(
        &self,
        execution_id: &ExecutionId,
        token: &str,
        call_id: &str,
    ) -> Result<Option<String>, ToolErrorEnvelope> {
        self.authorize(execution_id, token)?;
        self.states.replayed_response(execution_id, call_id)
    }
}
