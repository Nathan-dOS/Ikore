-- Feature 28 Sublayer 3A: explicit conversion of a database pipeline (Feature 25) into a
-- repository file (F28-Q41). Each row is the durable intent of one conversion: the legacy
-- definition it copied (recoverable), the file and revision it writes, and how far it got, so a
-- crash between writing the file and switching the active source is finished or undone.
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS legacy_pipeline_exports (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    legacy_pipeline_id TEXT NOT NULL,
    pipeline_id TEXT NOT NULL,
    legacy_version INTEGER NOT NULL CHECK (legacy_version >= 1),
    legacy_definition_json TEXT NOT NULL CHECK (json_valid(legacy_definition_json)),
    yaml_sha256 TEXT NOT NULL,
    -- The box's own state before the conversion, given back by an undo or an abandoned switch.
    legacy_activation_state TEXT NOT NULL DEFAULT 'ready'
        CHECK (legacy_activation_state IN ('ready', 'needs_edit')),
    legacy_needs_edit_reason TEXT,
    state TEXT NOT NULL CHECK (state IN ('planned', 'switched', 'restored', 'abandoned')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, legacy_pipeline_id)
);
