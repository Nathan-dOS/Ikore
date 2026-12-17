-- Feature 28 Sublayer 3B: the host-controlled return loop of repository pipeline agents
-- (N213-N220). One state row per execution and agent; one row per return round with the
-- trigger and the bounded failure excerpt it carried; one row per developer action, so the same
-- "One more round" click never starts two rounds.
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS pipeline_node_loops (
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('idle', 'round_scheduled', 'exhausted', 'passed', 'stopped')),
    auto_rounds_used INTEGER NOT NULL DEFAULT 0 CHECK (auto_rounds_used >= 0),
    manual_rounds_used INTEGER NOT NULL DEFAULT 0 CHECK (manual_rounds_used >= 0),
    elapsed_ms INTEGER NOT NULL DEFAULT 0 CHECK (elapsed_ms >= 0),
    last_trigger TEXT,
    last_digest_json TEXT,
    exhausted_reason TEXT,
    -- Findings the author contested on its last round, with its evidence (N299).
    contested_json TEXT CHECK (contested_json IS NULL OR json_valid(contested_json)),
    updated_at TEXT NOT NULL,
    PRIMARY KEY (execution_id, agent_id)
);

CREATE TABLE IF NOT EXISTS pipeline_loop_rounds (
    node_run_id TEXT PRIMARY KEY REFERENCES pipeline_node_runs(id) ON DELETE CASCADE,
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    trigger TEXT NOT NULL CHECK (trigger IN ('host_check_failed', 'invalid_artifact', 'reviewer_rejected')),
    kind TEXT NOT NULL CHECK (kind IN ('automatic', 'manual')),
    session_mode TEXT NOT NULL CHECK (session_mode IN ('same_session', 'new_session')),
    digest_json TEXT NOT NULL CHECK (json_valid(digest_json)),
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pipeline_loop_rounds_agent
    ON pipeline_loop_rounds(execution_id, agent_id, created_at);

-- What a return round guards (N216), written before the round starts so a crash cannot lose
-- it: the protected files' hashes, the last refusal and the last write-history entry before the
-- round. The protected files' bytes are copied beside the app's data.
CREATE TABLE IF NOT EXISTS pipeline_round_guards (
    node_run_id TEXT PRIMARY KEY REFERENCES pipeline_node_runs(id) ON DELETE CASCADE,
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    hashes_json TEXT NOT NULL CHECK (json_valid(hashes_json)),
    refusal_mark INTEGER NOT NULL,
    history_mark INTEGER NOT NULL,
    created_at TEXT NOT NULL
);

-- Files the developer saved in the app while a round was guarded: a protected file whose bytes
-- are exactly what the developer saved is theirs, not the round's (N216). Recorded only while
-- some round of the project is guarded.
CREATE TABLE IF NOT EXISTS pipeline_developer_saves (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    after_hash TEXT,
    saved_at TEXT NOT NULL
);

-- The reaction to a CLI failure drawn on the agent (N41): a run that waits for the quota reset,
-- or the one extra attempt after the CLI crashed or hung. The run is not claimed before
-- `not_before`.
CREATE TABLE IF NOT EXISTS pipeline_node_waits (
    node_run_id TEXT PRIMARY KEY REFERENCES pipeline_node_runs(id) ON DELETE CASCADE,
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    reason TEXT NOT NULL CHECK (reason IN ('quota', 'retry')),
    not_before TEXT NOT NULL,
    detail TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS pipeline_loop_actions (
    command_id TEXT PRIMARY KEY,
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    action TEXT NOT NULL CHECK (action IN ('more_round', 'edit_and_approve', 'stop')),
    outcome TEXT NOT NULL,
    applied_at TEXT NOT NULL
);
