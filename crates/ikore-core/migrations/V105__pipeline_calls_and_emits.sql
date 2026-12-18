-- Feature 28 Sublayer 3D: pipelines linked to one another (N10, N62, N63, N64, N69, N70, N111).
--
-- * `pipeline_exports` keeps the message an execution's exporter sent out (N62): the only thing
--   another pipeline ever receives from it.
-- * `pipeline_execution_links` is the causal chain: which execution started this one, how (a
--   call or an emit), and how many hops from the first (max_hops).
-- * `pipeline_calls` is one call and wait (N111): its id is the calling run's, so a message is
--   never delivered twice; the caller's next run waits for the answer without a slot.
-- * `pipeline_join_arrivals` holds the messages of a pipeline that waits for every source (N69).
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS pipeline_exports (
    execution_id TEXT PRIMARY KEY REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    node_run_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    fields_json TEXT NOT NULL CHECK (json_valid(fields_json)),
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS pipeline_execution_links (
    execution_id TEXT PRIMARY KEY REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    parent_execution_id TEXT NOT NULL,
    parent_node_run_id TEXT,
    kind TEXT NOT NULL CHECK (kind IN ('call', 'emit', 'join')),
    source_pipeline_id TEXT NOT NULL,
    hop_count INTEGER NOT NULL CHECK (hop_count >= 1),
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS pipeline_execution_links_parent
    ON pipeline_execution_links(parent_execution_id);

CREATE TABLE IF NOT EXISTS pipeline_calls (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    caller_execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    caller_agent_id TEXT NOT NULL,
    caller_node_run_id TEXT NOT NULL,
    resume_node_run_id TEXT NOT NULL,
    callee_pipeline_id TEXT NOT NULL,
    callee_execution_id TEXT,
    attempts INTEGER NOT NULL DEFAULT 1 CHECK (attempts >= 1),
    on_cancel TEXT NOT NULL CHECK (on_cancel IN ('continue', 'cancel_together', 'ask')),
    state TEXT NOT NULL
        CHECK (state IN ('pending', 'answered', 'failed', 'cancelled', 'abandoned')),
    message_json TEXT NOT NULL CHECK (json_valid(message_json)),
    response_json TEXT CHECK (response_json IS NULL OR json_valid(response_json)),
    error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS pipeline_calls_callee ON pipeline_calls(callee_execution_id);
CREATE INDEX IF NOT EXISTS pipeline_calls_resume ON pipeline_calls(resume_node_run_id);

CREATE TABLE IF NOT EXISTS pipeline_join_arrivals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    receiver_pipeline_id TEXT NOT NULL,
    source_pipeline_id TEXT NOT NULL,
    source_execution_id TEXT NOT NULL,
    hop_count INTEGER NOT NULL CHECK (hop_count >= 1),
    message_json TEXT NOT NULL CHECK (json_valid(message_json)),
    state TEXT NOT NULL CHECK (state IN ('waiting', 'used', 'timed_out', 'discarded')),
    arrived_at TEXT NOT NULL,
    deadline_at TEXT NOT NULL,
    UNIQUE (receiver_pipeline_id, source_execution_id)
);
