-- Feature 28 Sublayer 3F, cut 1: the "Create feature" journey as one execution (N248-N256;
-- I62-I76) and up to three questions an agent asks at once (N47, R70; I63).
--
-- * `pipeline_question_batches` holds the questions of one question checkpoint beyond the one it
--   shows, the answers given so far and the question shown now. The checkpoint stays pending until
--   every question is answered or skipped; only then does the agent run again, with all the
--   answers. An answer to a question already answered is refused.
--
-- * `forge_creations` is one journey: the feature it creates, the execution, the seed, what the
--   Preparar node froze, the models pinned for each agent, the budget, the step it stands at,
--   why it waits, and the versions the developer's approval saw.
-- * `forge_creation_artifacts` keeps every version of the Brief, the Plan, the plan's check and
--   the Assessment, with the host's notices.
-- * `forge_creation_cards` is the developer's answer to each card of a step (the Plan's tasks and
--   criteria, the suggested dependencies), bound to the version it was given on.
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS pipeline_question_batches (
    checkpoint_id TEXT PRIMARY KEY REFERENCES pipeline_checkpoints(id) ON DELETE CASCADE,
    questions_json TEXT NOT NULL CHECK (json_valid(questions_json)),
    answers_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(answers_json)),
    position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0),
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS forge_creations (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    feature_id TEXT NOT NULL UNIQUE,
    execution_id TEXT NOT NULL UNIQUE,
    seed_kind TEXT NOT NULL CHECK (seed_kind IN ('text', 'note', 'revision')),
    seed_note_id TEXT,
    seed_text TEXT NOT NULL,
    frozen_json TEXT NOT NULL CHECK (json_valid(frozen_json)),
    models_json TEXT NOT NULL CHECK (json_valid(models_json)),
    budget_tokens INTEGER NOT NULL CHECK (budget_tokens > 0),
    budget_ms INTEGER NOT NULL CHECK (budget_ms > 0),
    step TEXT NOT NULL CHECK (step IN (
        'conversation', 'plan', 'assessment', 'dependencies', 'wave', 'ready', 'done',
        'archived', 'stopped'
    )),
    pause_reason TEXT,
    approved_brief_version INTEGER,
    approved_plan_version INTEGER,
    archive_reason TEXT,
    wave TEXT CHECK (wave IS NULL OR wave IN ('current', 'next', 'horizon')),
    wave_suggested TEXT CHECK (wave_suggested IS NULL OR wave_suggested IN ('current', 'next', 'horizon')),
    ready_action TEXT CHECK (ready_action IS NULL OR ready_action IN ('leave_in_wave', 'implement_now')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_forge_creations_project ON forge_creations(project_id, step);

-- Link between a Companion note seed and the Forge feature started from it (`N244`, `I72`).
CREATE TABLE IF NOT EXISTS companion_note_feature_links (
    note_id TEXT NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    feature_id TEXT NOT NULL,
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    linked_at TEXT NOT NULL,
    PRIMARY KEY (note_id, feature_id)
);
CREATE INDEX IF NOT EXISTS idx_companion_note_feature_links_note
    ON companion_note_feature_links(project_id, note_id);

CREATE TABLE IF NOT EXISTS forge_creation_artifacts (
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('brief', 'plan', 'plan_check', 'assessment', 'preflight_inputs')),
    version INTEGER NOT NULL CHECK (version >= 1),
    artifact_json TEXT NOT NULL CHECK (json_valid(artifact_json)),
    notices_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(notices_json)),
    execution_run TEXT,
    created_at TEXT NOT NULL,
    PRIMARY KEY (creation_id, kind, version)
);

CREATE TABLE IF NOT EXISTS forge_creation_cards (
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    step TEXT NOT NULL CHECK (step IN ('plan', 'dependencies')),
    version INTEGER NOT NULL CHECK (version >= 1),
    card TEXT NOT NULL,
    decision TEXT NOT NULL CHECK (decision IN ('accept', 'adjust', 'refuse')),
    note TEXT,
    decided_at TEXT NOT NULL,
    PRIMARY KEY (creation_id, step, version, card)
);

CREATE TABLE IF NOT EXISTS forge_creation_assumption_flags (
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    assumption_id TEXT NOT NULL,
    flagged_at TEXT NOT NULL,
    PRIMARY KEY (creation_id, assumption_id)
);

-- "Mudar" (I71): what the developer changed in an earlier step, for the agent that redoes it.
-- `after_version` is the step's latest artifact when the change was asked; the note reaches the
-- agent until it delivers a newer one.
CREATE TABLE IF NOT EXISTS forge_creation_changes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    step TEXT NOT NULL CHECK (step IN ('conversation', 'plan', 'assessment', 'dependencies', 'wave')),
    after_version INTEGER NOT NULL CHECK (after_version >= 0),
    note TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_forge_creation_changes_step
    ON forge_creation_changes(creation_id, step, id);
