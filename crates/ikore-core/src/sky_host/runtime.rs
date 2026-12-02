//! Live per-`ExecutionId` token, budget, proposal, and replay registry interface (`E2`, `E3`, `4e`).

use ikore_sky::tools::{ExecutionId, ProposeStarItem, TokenRevocationEvent, ToolErrorEnvelope};

/// Ephemeral 256-bit execution token issued by `AppCore` for one `ExecutionId` (`E2`, `ST-R10`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedExecutionToken {
    pub execution_id: ExecutionId,
    pub plaintext_token: String,
    pub branch_ref: String,
}

/// Host registry isolating tokens, live query budgets, prepared proposals, and replay keys
/// strictly by `ExecutionId` (`E2`, `E3`, `E12`).
#[derive(Debug)]
pub struct ExecutionRegistry {
    _private: (),
}

impl Default for ExecutionRegistry {
    fn default() -> Self {
        todo!("sky:4e")
    }
}

impl ExecutionRegistry {
    /// Creates an empty per-execution registry (`E2`, `E3`).
    pub fn new() -> Self {
        todo!("sky:4e")
    }

    /// Issues an ephemeral 256-bit token bound to `execution_id` and `branch_ref` with a live query budget (`E2`, `E3`).
    pub fn issue_token(
        &mut self,
        _execution_id: ExecutionId,
        _branch_ref: &str,
        _query_limit: u32,
    ) -> IssuedExecutionToken {
        todo!("sky:4e")
    }

    /// Applies a host lifecycle event according to `sky.mcp.revocation_policy` (`E2`, `ST-R10`).
    ///
    /// A host commit on the same branch keeps tokens of concurrent executions valid;
    /// ending or cancelling an execution revokes only that execution's token.
    pub fn apply_revocation_event(
        &mut self,
        _event: TokenRevocationEvent,
        _target_execution: Option<&ExecutionId>,
        _branch_ref: Option<&str>,
    ) {
        todo!("sky:4e")
    }

    /// Verifies that `token` is currently valid for `execution_id` (`E2`, `E3`).
    pub fn authorize(
        &self,
        _execution_id: &ExecutionId,
        _token: &str,
    ) -> Result<(), ToolErrorEnvelope> {
        todo!("sky:4e")
    }

    /// Authorizes `token` for `execution_id`, enforces per-execution replay idempotency on
    /// `call_id`, debits `query_count` from that execution's live budget, and returns the
    /// remaining balance (`E2`, `E3`, `ST-R04`).
    pub fn debit_search_query(
        &mut self,
        _execution_id: &ExecutionId,
        _token: &str,
        _query_count: u32,
        _call_id: &str,
        _cached_response_json: &str,
    ) -> Result<u32, ToolErrorEnvelope> {
        todo!("sky:4e")
    }

    /// Reads the live remaining query budget for `execution_id` (`E2`, `E3`).
    pub fn remaining_budget(&self, _execution_id: &ExecutionId) -> Result<u32, ToolErrorEnvelope> {
        todo!("sky:4e")
    }

    /// Stages a validated proposal in memory isolated to `execution_id` (`E3`, `ST-R08`).
    pub fn stage_proposal(
        &mut self,
        _execution_id: &ExecutionId,
        _token: &str,
        _proposal_key: &str,
        _item: ProposeStarItem,
    ) -> Result<(), ToolErrorEnvelope> {
        todo!("sky:4e")
    }

    /// Lists proposal keys staged exclusively for `execution_id` (`E3`, `ST-R08`).
    pub fn prepared_proposal_keys(
        &self,
        _execution_id: &ExecutionId,
        _token: &str,
    ) -> Result<Vec<String>, ToolErrorEnvelope> {
        todo!("sky:4e")
    }

    /// Looks up a previously cached replay payload for `(execution_id, call_id)` (`E3`, `ST-R04`).
    pub fn lookup_replay(
        &self,
        _execution_id: &ExecutionId,
        _token: &str,
        _call_id: &str,
    ) -> Result<Option<String>, ToolErrorEnvelope> {
        todo!("sky:4e")
    }
}
