-- Feature 28 Sublayer 3A: repository pipeline definitions (`.ikore/pipelines/<id>.yaml`,
-- N49, N98, F28-Q40), their local activation and approved access (F28-Q47), personal labels
-- with a searchable history (F28-Q40), definitions the app keeps for a project without edit
-- permission (N22) and the project's access ceiling (N40).
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

-- What the host last read for each definition of a project. The file on the active branch
-- (or the app copy) stays the source of truth; this row caches its revision and verdict.
CREATE TABLE IF NOT EXISTS pipeline_definitions (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id TEXT NOT NULL,
    storage TEXT NOT NULL CHECK (storage IN ('repository', 'app')),
    relative_path TEXT NOT NULL,
    branch TEXT,
    state TEXT NOT NULL CHECK (state IN ('valid', 'invalid', 'missing', 'removed')),
    content_sha256 TEXT,
    name TEXT,
    definition_json TEXT,
    problems_json TEXT NOT NULL DEFAULT '[]',
    discovered_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, pipeline_id)
);

-- Discovery never activates (F28-Q47): a row here is the developer's local consent, bound to
-- the revision whose access they approved. A later revision that reaches further waits in
-- `pending_*` with the changes to show.
CREATE TABLE IF NOT EXISTS pipeline_activations (
    project_id TEXT NOT NULL,
    pipeline_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('active', 'needs_confirmation', 'disabled')),
    approved_sha256 TEXT NOT NULL,
    approved_access_json TEXT NOT NULL,
    pending_sha256 TEXT,
    pending_changes_json TEXT,
    activated_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, pipeline_id),
    FOREIGN KEY (project_id, pipeline_id)
        REFERENCES pipeline_definitions(project_id, pipeline_id) ON DELETE CASCADE
);

-- Personal names never touch the repository (F28-Q40); the history keeps old names findable.
CREATE TABLE IF NOT EXISTS pipeline_label_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id TEXT NOT NULL,
    label TEXT NOT NULL,
    previous_label TEXT,
    set_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pipeline_label_history_pipeline
    ON pipeline_label_history(project_id, pipeline_id, id);

-- N22: a project the developer may not edit keeps its definitions in the app.
CREATE TABLE IF NOT EXISTS pipeline_app_definitions (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id TEXT NOT NULL,
    yaml_text TEXT NOT NULL,
    content_sha256 TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, pipeline_id)
);

-- N40, N22: what any agent of this project may do at most. No row means no ceiling.
CREATE TABLE IF NOT EXISTS project_access_ceilings (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    repository_edit INTEGER NOT NULL DEFAULT 1 CHECK (repository_edit IN (0, 1)),
    run_commands INTEGER NOT NULL DEFAULT 1 CHECK (run_commands IN (0, 1)),
    internet INTEGER NOT NULL DEFAULT 1 CHECK (internet IN (0, 1)),
    external_mcp INTEGER NOT NULL DEFAULT 1 CHECK (external_mcp IN (0, 1)),
    updated_at TEXT NOT NULL
);
