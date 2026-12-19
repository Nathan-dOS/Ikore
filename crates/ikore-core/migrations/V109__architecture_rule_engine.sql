-- Feature 28 Sublayer 3G, cut 3: the rule engine (N274, N281, N283, N290; I84, I85).
--
-- * `architecture_engine_heads` is the revision the engine last checked in a project.
-- * `architecture_rule_states` is what each accepted rule found at that revision: a violation
--   that was already there is never a new card.
-- * `architecture_cards` is each card for the developer: an exception made by hand, an exception
--   that expired, "Update the portrait" and "Portrait this part". One open card per subject.
-- * `architecture_close_findings` is what the close of a pulsation found against the rules and
--   the declared fit: the Integrator and the checkpoint read it, and the engine never repeats it
--   as a card.
-- * `architecture_task_fits` is the fit a task declared (`FitDeclarationV1`), read at its close.
-- * `architecture_part_offers` is each part already offered a portrait at 100%: once only.
-- * `architecture_portrait_scopes` and `architecture_portrait_paths` are the part a portrait
--   outside a charge updates and the files it wrote, for its own commit.
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS architecture_engine_heads (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    branch_ref TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    graph_key TEXT NOT NULL,
    checked_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS architecture_rule_states (
    rule_id TEXT PRIMARY KEY REFERENCES architecture_rules(id) ON DELETE CASCADE,
    head_oid TEXT NOT NULL,
    violations_json TEXT NOT NULL CHECK (json_valid(violations_json)),
    checked_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS architecture_cards (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN (
        'manual_exception', 'exception_expired', 'update_portrait', 'portrait_part'
    )),
    subject TEXT NOT NULL,
    rule_id TEXT,
    path TEXT,
    part TEXT,
    detail_json TEXT NOT NULL CHECK (json_valid(detail_json)),
    state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'resolved', 'dismissed')),
    resolution TEXT,
    created_at TEXT NOT NULL,
    resolved_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_architecture_cards_open
    ON architecture_cards(project_id, kind, subject) WHERE state = 'open';
CREATE INDEX IF NOT EXISTS idx_architecture_cards_project
    ON architecture_cards(project_id, state, created_at);

CREATE TABLE IF NOT EXISTS architecture_close_findings (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pulsation_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN (
        'rule_broken', 'beyond_exception', 'within_exception', 'undeclared_module',
        'undeclared_dependency'
    )),
    subject TEXT NOT NULL,
    rule_id TEXT,
    path TEXT,
    message TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (pulsation_id, kind, subject)
);
CREATE INDEX IF NOT EXISTS idx_architecture_close_findings_rule
    ON architecture_close_findings(project_id, rule_id, path);

CREATE TABLE IF NOT EXISTS architecture_task_fits (
    pulsation_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    fit_json TEXT NOT NULL CHECK (json_valid(fit_json)),
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS architecture_part_offers (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    part TEXT NOT NULL,
    offered_at TEXT NOT NULL,
    PRIMARY KEY (project_id, part)
);

CREATE TABLE IF NOT EXISTS architecture_portrait_scopes (
    portrait_id TEXT PRIMARY KEY REFERENCES architecture_portraits(id) ON DELETE CASCADE,
    part TEXT,
    changes_json TEXT NOT NULL CHECK (json_valid(changes_json)),
    commit_sha TEXT,
    committed INTEGER NOT NULL DEFAULT 0 CHECK (committed IN (0, 1)),
    commit_failures INTEGER NOT NULL DEFAULT 0 CHECK (commit_failures >= 0)
);

CREATE TABLE IF NOT EXISTS architecture_portrait_paths (
    portrait_id TEXT NOT NULL REFERENCES architecture_portraits(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    PRIMARY KEY (portrait_id, path)
);
