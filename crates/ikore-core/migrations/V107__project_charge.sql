-- Feature 28 Sublayer 3G, cut 1: the charge of the whole project (N260-N265, N267; I78-I80).
--
-- * `project_charges` is one charge the developer chose ("Load the whole project now" or "Load
--   the rest"): the branch and revision it was pinned to, its state, its count and estimate
--   (`ChargeEstimateV1`), pause, quota and its own token ceiling. One live charge per project.
-- * `project_charge_batches` is each batch of the Sky Charter the charge ran: the sample or a
--   batch of layer 2, its execution, and what it measured.
-- * `project_charge_paths` is each `observatory/` file a layer of the charge wrote: the layer's
--   commit takes exactly these, never the developer's own edits nor another execution's.
-- * `project_charge_commits` is the one commit of each finished layer, only `observatory/` files.
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS project_charges (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    branch_ref TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN (
        'sampling', 'awaiting_confirmation', 'layer_1', 'layer_2', 'layer_3', 'layer_4',
        'review', 'done', 'stopped'
    )),
    paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
    pause_reason TEXT,
    may_exceed_quota INTEGER NOT NULL DEFAULT 0 CHECK (may_exceed_quota IN (0, 1)),
    token_ceiling INTEGER CHECK (token_ceiling IS NULL OR token_ceiling > 0),
    started_from TEXT NOT NULL CHECK (started_from IN ('consent', 'load_the_rest')),
    backend TEXT NOT NULL,
    model TEXT NOT NULL,
    resume_seq INTEGER NOT NULL DEFAULT 0 CHECK (resume_seq >= 0),
    commit_failures INTEGER NOT NULL DEFAULT 0 CHECK (commit_failures >= 0),
    estimate_json TEXT NOT NULL CHECK (json_valid(estimate_json)),
    note TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    finished_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_project_charges_live
    ON project_charges(project_id) WHERE state NOT IN ('done', 'stopped');

CREATE TABLE IF NOT EXISTS project_charge_batches (
    charge_id TEXT NOT NULL REFERENCES project_charges(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL CHECK (seq >= 1),
    phase TEXT NOT NULL CHECK (phase IN ('sample', 'layer_2')),
    execution_id TEXT NOT NULL UNIQUE,
    symbols INTEGER NOT NULL CHECK (symbols >= 0),
    state TEXT NOT NULL CHECK (state IN ('running', 'completed', 'failed')),
    tokens INTEGER,
    duration_ms INTEGER,
    created_at TEXT NOT NULL,
    finished_at TEXT,
    PRIMARY KEY (charge_id, seq)
);

CREATE TABLE IF NOT EXISTS project_charge_commits (
    charge_id TEXT NOT NULL REFERENCES project_charges(id) ON DELETE CASCADE,
    layer INTEGER NOT NULL CHECK (layer BETWEEN 1 AND 4),
    commit_sha TEXT,
    branch_ref TEXT NOT NULL,
    files INTEGER NOT NULL CHECK (files >= 0),
    created_at TEXT NOT NULL,
    PRIMARY KEY (charge_id, layer)
);

CREATE TABLE IF NOT EXISTS project_charge_paths (
    charge_id TEXT NOT NULL REFERENCES project_charges(id) ON DELETE CASCADE,
    layer INTEGER NOT NULL CHECK (layer BETWEEN 1 AND 4),
    path TEXT NOT NULL,
    PRIMARY KEY (charge_id, layer, path)
);
