-- F28 3A-3E. Independent pins for work that can outlive an approval, deadline or CLI.
-- Additive only. No synthetic authority for V113 rows. user_version remains 1.
CREATE TABLE IF NOT EXISTS pipeline_execution_servers (
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    server_id TEXT NOT NULL,
    config_hash TEXT NOT NULL,
    PRIMARY KEY (execution_id, agent_id, server_id)
);

CREATE TABLE IF NOT EXISTS pipeline_schedule_revisions (
    event_id INTEGER PRIMARY KEY REFERENCES pipeline_schedule_events(id) ON DELETE CASCADE,
    content_sha256 TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS pipeline_join_revisions (
    arrival_id INTEGER PRIMARY KEY REFERENCES pipeline_join_arrivals(id) ON DELETE CASCADE,
    content_sha256 TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS pipeline_terminal_accounts (
    terminal_run_id TEXT PRIMARY KEY REFERENCES terminal_runs(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS star_repair_conflicts (
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    star_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    PRIMARY KEY (execution_id, star_id)
);
