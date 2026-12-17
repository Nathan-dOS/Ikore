-- Feature 28 Sublayer 3A: executions of repository pipeline definitions as a graph.
-- An execution pins the revision it started from (N66); each agent is a node that runs one or
-- more times (`run X of Y`, N220) with the agent version it used (N65); a node's output reaches
-- only the agents its links name (N15); edits of a node not yet run apply to this execution
-- (N8), edits of a running node only to a re-run (N9).
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS pipeline_executions (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id TEXT NOT NULL,
    storage TEXT NOT NULL CHECK (storage IN ('repository', 'app')),
    relative_path TEXT NOT NULL,
    branch TEXT,
    content_sha256 TEXT NOT NULL,
    definition_json TEXT NOT NULL CHECK (json_valid(definition_json)),
    trigger_kind TEXT NOT NULL
        CHECK (trigger_kind IN ('manual', 'app_action', 'default_event', 'domain_event', 'rerun')),
    trigger_key TEXT,
    trigger_payload TEXT,
    origin TEXT NOT NULL CHECK (origin IN ('developer', 'background')),
    input_text TEXT,
    status TEXT NOT NULL CHECK (status IN (
        'queued', 'running', 'paused', 'completed', 'failed', 'cancelled', 'interrupted'
    )),
    pause_requested INTEGER NOT NULL DEFAULT 0 CHECK (pause_requested IN (0, 1)),
    rerun_of TEXT REFERENCES pipeline_executions(id) ON DELETE SET NULL,
    rerun_from_agent TEXT,
    error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    finished_at TEXT
);
-- One execution per event and pipeline, even when the event is delivered twice.
CREATE UNIQUE INDEX IF NOT EXISTS idx_pipeline_executions_trigger
    ON pipeline_executions(project_id, pipeline_id, trigger_key) WHERE trigger_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_pipeline_executions_active
    ON pipeline_executions(project_id, pipeline_id, status, created_at);

CREATE TABLE IF NOT EXISTS pipeline_node_runs (
    id TEXT PRIMARY KEY,
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    run_index INTEGER NOT NULL CHECK (run_index >= 1),
    agent_version TEXT NOT NULL,
    agent_json TEXT NOT NULL CHECK (json_valid(agent_json)),
    status TEXT NOT NULL CHECK (status IN (
        'waiting', 'running', 'completed', 'failed', 'cancelled', 'interrupted', 'reused'
    )),
    reused_from TEXT REFERENCES pipeline_node_runs(id) ON DELETE SET NULL,
    output_text TEXT,
    terminal_run_id TEXT,
    slot_token TEXT,
    error TEXT,
    created_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,
    UNIQUE (execution_id, agent_id, run_index)
);
CREATE INDEX IF NOT EXISTS idx_pipeline_node_runs_status
    ON pipeline_node_runs(status, execution_id);

-- What a node handed to one recipient: only that recipient reads it (N15).
CREATE TABLE IF NOT EXISTS pipeline_artifacts (
    id TEXT PRIMARY KEY,
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    node_run_id TEXT NOT NULL REFERENCES pipeline_node_runs(id) ON DELETE CASCADE,
    producer_agent TEXT NOT NULL,
    recipient_agent TEXT NOT NULL,
    artifact_type TEXT,
    format TEXT NOT NULL CHECK (format IN ('json', 'markdown', 'text')),
    content TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pipeline_artifacts_recipient
    ON pipeline_artifacts(execution_id, recipient_agent);

-- A developer editing an agent of a live execution (N8, N9). While an edit is open, the node it
-- edits does not start; a saved edit of a node not yet run is the version this execution uses.
CREATE TABLE IF NOT EXISTS pipeline_node_edits (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('editing', 'saved', 'cancelled')),
    applies_to TEXT NOT NULL CHECK (applies_to IN ('this_execution', 'rerun')),
    agent_json TEXT,
    agent_version TEXT,
    started_at TEXT NOT NULL,
    finished_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_pipeline_node_edits_open
    ON pipeline_node_edits(execution_id, agent_id) WHERE state = 'editing';
