-- Feature 28 Sublayer 3E: the app's default pipelines outside the pulsation (N221, N222, N225,
-- N227, N230; I55, I56, I57, I61).
--
-- * `pipeline_default_overrides` holds what the developer changed about a default in one
--   project: today only turning it off. A default without a row is on.
-- * `pipeline_default_events` records a default that ended before any model call (no consent,
--   nothing to chart, no CLI), so the reason stays visible without an execution.
-- * `star_repair_items` is the queue of stale Stars per project and branch (N154): events that
--   arrive during a round wait here for the next one; a Star is in one round at a time, and an
--   older generation never requeues a Star a newer one already settled.
-- * `star_repair_approvals` holds the proposals the repair may not publish alone (N222): a human
--   Star, a decision, a deletion or a conflict of meaning waits for the developer without
--   holding the rest.
-- * `sky_chart_selections` records what one gradual chart chose, from where and why that many
--   (N225, I56); `sky_chart_misses` keeps the symbols a chart could not describe at a commit.
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS pipeline_default_overrides (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('disabled')),
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, pipeline_id)
);

CREATE TABLE IF NOT EXISTS pipeline_default_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('skipped', 'started', 'queued')),
    reason TEXT NOT NULL,
    execution_id TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pipeline_default_events_project
    ON pipeline_default_events(project_id, pipeline_id, id);

CREATE TABLE IF NOT EXISTS star_repair_items (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    branch_ref TEXT NOT NULL,
    star_id TEXT NOT NULL,
    constellation_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN (
        'pending', 'in_round', 'published', 'parked', 'quarantined', 'dropped'
    )),
    cause_json TEXT NOT NULL CHECK (json_valid(cause_json)),
    generation_seq INTEGER NOT NULL,
    head_oid TEXT NOT NULL,
    stale_again INTEGER NOT NULL DEFAULT 0 CHECK (stale_again IN (0, 1)),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    execution_id TEXT,
    reason TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, branch_ref, star_id)
);
CREATE INDEX IF NOT EXISTS idx_star_repair_items_state
    ON star_repair_items(project_id, branch_ref, state, created_at);

CREATE TABLE IF NOT EXISTS star_repair_approvals (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    branch_ref TEXT NOT NULL,
    star_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    reason TEXT NOT NULL CHECK (reason IN ('human_author', 'decision', 'delete', 'conflict')),
    item_json TEXT NOT NULL CHECK (json_valid(item_json)),
    state TEXT NOT NULL CHECK (state IN ('waiting', 'deciding', 'approved', 'rejected', 'failed')),
    outcome TEXT,
    created_at TEXT NOT NULL,
    decided_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_star_repair_approvals_waiting
    ON star_repair_approvals(project_id, state, created_at);

CREATE TABLE IF NOT EXISTS sky_chart_selections (
    execution_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    branch_ref TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    origin TEXT NOT NULL CHECK (origin IN ('pulsation', 'observatory')),
    pulsation_id TEXT,
    k INTEGER NOT NULL CHECK (k >= 1),
    eligible INTEGER NOT NULL CHECK (eligible >= 0),
    justification TEXT NOT NULL,
    symbols_json TEXT NOT NULL CHECK (json_valid(symbols_json)),
    created_at TEXT NOT NULL,
    published_at TEXT
);

CREATE TABLE IF NOT EXISTS sky_chart_misses (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    locator TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    attempts INTEGER NOT NULL CHECK (attempts >= 1),
    reason TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, path, locator)
);
