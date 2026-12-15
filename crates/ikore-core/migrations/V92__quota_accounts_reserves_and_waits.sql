-- Feature 28 Sublayer 2B: Structured failures, per-account quota waits,
-- project-level CLI accounts, opt-in agent fallback reserves & history,
-- and context compaction records.
--
-- Additive migration only: does NOT alter existing table shapes and does NOT
-- bump PRAGMA user_version (FORMAT remains 1).

CREATE TABLE IF NOT EXISTS cli_accounts (
    id TEXT PRIMARY KEY,
    backend TEXT NOT NULL,
    label TEXT NOT NULL,
    is_primary INTEGER NOT NULL DEFAULT 0 CHECK (is_primary IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_cli_accounts_backend_label
    ON cli_accounts(backend, label);

CREATE TABLE IF NOT EXISTS project_cli_accounts (
    project_id TEXT NOT NULL,
    backend TEXT NOT NULL,
    account_id TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, backend)
);

CREATE TABLE IF NOT EXISTS project_allowed_models (
    project_id TEXT NOT NULL,
    backend TEXT NOT NULL,
    model TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, backend, model)
);

CREATE TABLE IF NOT EXISTS pipeline_quota_overrides (
    project_id TEXT NOT NULL,
    pipeline_id TEXT NOT NULL,
    may_exceed_quota INTEGER NOT NULL DEFAULT 0 CHECK (may_exceed_quota IN (0, 1)),
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, pipeline_id)
);

CREATE TABLE IF NOT EXISTS agent_fallback_configs (
    project_id TEXT NOT NULL,
    pipeline_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    reserves_json TEXT NOT NULL DEFAULT '[]',
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, pipeline_id, agent_id)
);

CREATE TABLE IF NOT EXISTS quota_wait_states (
    execution_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    backend TEXT NOT NULL,
    account_id TEXT NOT NULL,
    session_id TEXT,
    priority TEXT NOT NULL,
    waiting_quota_until TEXT,
    quota_window TEXT,
    auto_resume INTEGER NOT NULL DEFAULT 1 CHECK (auto_resume IN (0, 1)),
    consecutive_failed_resumes INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    status TEXT NOT NULL DEFAULT 'waiting',
    last_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_quota_wait_states_status_until
    ON quota_wait_states(status, next_attempt_at, created_at);

CREATE TABLE IF NOT EXISTS agent_fallback_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    execution_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    from_backend TEXT NOT NULL,
    from_model TEXT,
    from_account_id TEXT NOT NULL,
    to_backend TEXT NOT NULL,
    to_model TEXT NOT NULL,
    to_account_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_agent_fallback_history_execution
    ON agent_fallback_history(execution_id, id);

CREATE TABLE IF NOT EXISTS context_compaction_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    execution_id TEXT NOT NULL,
    run_id TEXT,
    agent_label TEXT NOT NULL,
    backend TEXT NOT NULL,
    compacted_at TEXT NOT NULL,
    display_text TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_context_compaction_events_execution
    ON context_compaction_events(execution_id, id);
