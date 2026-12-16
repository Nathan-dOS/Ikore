-- Feature 28 Sublayer 2C: Local agent permission overrides, permission refusal
-- audit trail, CLI subagent telemetry, external MCP server registry (env var
-- references only, never plaintext secrets), and 1-line typed agent summaries.
--
-- Additive migration only: does NOT alter existing table shapes and does NOT
-- bump PRAGMA user_version (FORMAT remains 1).

CREATE TABLE IF NOT EXISTS agent_permission_overrides (
    project_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    action_kind TEXT NOT NULL,
    action_value TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, agent_id, action_kind, action_value)
);

CREATE TABLE IF NOT EXISTS permission_refusal_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    execution_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    agent_label TEXT NOT NULL,
    action TEXT NOT NULL,
    display_text TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_permission_refusal_events_exec
    ON permission_refusal_events(execution_id, agent_id, action);

CREATE TABLE IF NOT EXISTS cli_subagent_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    execution_id TEXT NOT NULL,
    run_id TEXT,
    backend TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    subagent_name TEXT NOT NULL,
    task_summary TEXT NOT NULL,
    allowed INTEGER NOT NULL DEFAULT 0 CHECK (allowed IN (0, 1)),
    started_at TEXT NOT NULL,
    finished_at TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_cli_subagent_events_exec
    ON cli_subagent_events(execution_id, id);

CREATE TABLE IF NOT EXISTS external_mcp_servers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    command TEXT NOT NULL,
    args_json TEXT NOT NULL DEFAULT '[]',
    env_var_refs_json TEXT NOT NULL DEFAULT '[]',
    active_by_default INTEGER NOT NULL DEFAULT 0 CHECK (active_by_default IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS execution_agent_summaries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    execution_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    agent_label TEXT NOT NULL,
    action TEXT NOT NULL,
    where_target TEXT NOT NULL,
    next_step TEXT NOT NULL,
    display_line TEXT NOT NULL,
    valid INTEGER NOT NULL DEFAULT 1 CHECK (valid IN (0, 1)),
    invalid_reason TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_execution_agent_summaries_exec
    ON execution_agent_summaries(execution_id, id);
