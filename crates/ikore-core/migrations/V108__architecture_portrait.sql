-- Feature 28 Sublayer 3G, cut 2: module summaries, the architecture portrait and its proposals
-- (N261, N265, N266, N268-N273, N275; I81-I83).
--
-- * `project_charge_steps` is each execution of layers 3 and 4 of a charge: a batch of module
--   summaries, or the Teodolito's portrait, with what it measured.
-- * `project_charge_summaries` is each Constellation layer 3 summarized or skipped, so a resumed
--   charge never asks twice, and each one the summarizer left out, asked at most twice.
-- * `project_charge_resume_points` is where the failed steps of layers 3 and 4 start counting
--   again after the developer resumed the charge.
-- * `project_charge_portrait_models` is the strongest model the project allowed for the
--   Teodolito, pinned when the charge started (N265).
-- * `architecture_portraits` is a portrait: the facts the app computed, the map the Teodolito
--   wrote, the model, and the developer's review of the portrait itself.
-- * `architecture_proposals` is each decision the Teodolito proposed, with the app's own count,
--   band, order and the developer's answer. Nothing here is a rule until accepted; a newer
--   portrait supersedes the pending proposals of the older ones.
-- * `architecture_refusals` remembers a refused pattern and its evidence: it comes back only
--   when the evidence changes.
-- * `architecture_rules` is each accepted rule (`ArchitectureRuleV1`), the only input of the
--   rule engine; `architecture_decision_paths` is what accepting one wrote in `observatory/`.
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS project_charge_steps (
    charge_id TEXT NOT NULL REFERENCES project_charges(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL CHECK (seq >= 1),
    phase TEXT NOT NULL CHECK (phase IN ('layer_3', 'layer_4')),
    execution_id TEXT NOT NULL UNIQUE,
    items_json TEXT NOT NULL CHECK (json_valid(items_json)),
    state TEXT NOT NULL CHECK (state IN ('running', 'completed', 'failed')),
    tokens INTEGER,
    duration_ms INTEGER,
    created_at TEXT NOT NULL,
    finished_at TEXT,
    PRIMARY KEY (charge_id, seq)
);

CREATE TABLE IF NOT EXISTS project_charge_summaries (
    charge_id TEXT NOT NULL REFERENCES project_charges(id) ON DELETE CASCADE,
    constellation_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('summarized', 'skipped', 'missed')),
    attempts INTEGER NOT NULL DEFAULT 1 CHECK (attempts >= 1),
    PRIMARY KEY (charge_id, constellation_id)
);

CREATE TABLE IF NOT EXISTS project_charge_resume_points (
    charge_id TEXT PRIMARY KEY REFERENCES project_charges(id) ON DELETE CASCADE,
    step_seq INTEGER NOT NULL CHECK (step_seq >= 0)
);

CREATE TABLE IF NOT EXISTS project_charge_portrait_models (
    charge_id TEXT PRIMARY KEY REFERENCES project_charges(id) ON DELETE CASCADE,
    backend TEXT NOT NULL,
    model TEXT NOT NULL,
    light INTEGER NOT NULL CHECK (light IN (0, 1)),
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS architecture_portraits (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    charge_id TEXT REFERENCES project_charges(id) ON DELETE SET NULL,
    execution_id TEXT NOT NULL UNIQUE,
    branch_ref TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    facts_json TEXT NOT NULL CHECK (json_valid(facts_json)),
    map_json TEXT CHECK (map_json IS NULL OR json_valid(map_json)),
    backend TEXT NOT NULL,
    model TEXT NOT NULL,
    light INTEGER NOT NULL CHECK (light IN (0, 1)),
    hub_constellation TEXT,
    review_state TEXT NOT NULL DEFAULT 'pending'
        CHECK (review_state IN ('pending', 'accepted', 'adjusted')),
    review_commit TEXT,
    created_at TEXT NOT NULL,
    reviewed_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_architecture_portraits_project
    ON architecture_portraits(project_id, created_at);

CREATE TABLE IF NOT EXISTS architecture_proposals (
    id TEXT PRIMARY KEY,
    portrait_id TEXT NOT NULL REFERENCES architecture_portraits(id) ON DELETE CASCADE,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    rank INTEGER NOT NULL CHECK (rank >= 1),
    key TEXT NOT NULL,
    level TEXT NOT NULL CHECK (level IN ('system', 'parts', 'modules')),
    band TEXT NOT NULL CHECK (band IN ('rule', 'near_rule', 'fact')),
    checker TEXT NOT NULL CHECK (checker IN ('app', 'agent')),
    origin TEXT NOT NULL CHECK (origin IN ('observed', 'declared', 'both')),
    divergence INTEGER NOT NULL CHECK (divergence IN (0, 1)),
    queue TEXT NOT NULL CHECK (queue IN ('queue', 'more', 'fact')),
    decision_json TEXT NOT NULL CHECK (json_valid(decision_json)),
    fingerprint TEXT NOT NULL,
    cases INTEGER NOT NULL CHECK (cases >= 0),
    exceptions_json TEXT NOT NULL CHECK (json_valid(exceptions_json)),
    state TEXT NOT NULL DEFAULT 'pending'
        CHECK (state IN ('pending', 'accepted', 'refused', 'neither', 'superseded')),
    resolution TEXT CHECK (resolution IS NULL OR resolution IN (
        'accept', 'accept_with_exceptions', 'accept_as_debt', 'refuse', 'document_wins',
        'code_wins', 'neither'
    )),
    rule_id TEXT,
    commit_sha TEXT,
    decided_at TEXT,
    UNIQUE (portrait_id, key)
);
CREATE INDEX IF NOT EXISTS idx_architecture_proposals_project
    ON architecture_proposals(project_id, state, queue, rank);

CREATE TABLE IF NOT EXISTS architecture_refusals (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    fingerprint TEXT NOT NULL,
    band TEXT NOT NULL CHECK (band IN ('rule', 'near_rule', 'fact')),
    cases INTEGER NOT NULL CHECK (cases >= 0),
    refused_at TEXT NOT NULL,
    PRIMARY KEY (project_id, fingerprint)
);

CREATE TABLE IF NOT EXISTS architecture_rules (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    proposal_id TEXT NOT NULL UNIQUE REFERENCES architecture_proposals(id) ON DELETE CASCADE,
    checker TEXT NOT NULL CHECK (checker IN ('app', 'agent')),
    rule_json TEXT NOT NULL CHECK (json_valid(rule_json)),
    state TEXT NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'retired')),
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_architecture_rules_project
    ON architecture_rules(project_id, state, checker);

CREATE TABLE IF NOT EXISTS architecture_decision_paths (
    proposal_id TEXT NOT NULL REFERENCES architecture_proposals(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    PRIMARY KEY (proposal_id, path)
);
