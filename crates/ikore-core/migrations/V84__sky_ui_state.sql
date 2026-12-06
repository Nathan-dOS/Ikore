CREATE TABLE sky_ui_flags (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    flag TEXT NOT NULL,
    set_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

CREATE UNIQUE INDEX idx_sky_ui_flags_project
    ON sky_ui_flags(project_id, flag)
    WHERE project_id IS NOT NULL;

CREATE UNIQUE INDEX idx_sky_ui_flags_user
    ON sky_ui_flags(flag)
    WHERE project_id IS NULL;

CREATE TABLE sky_dismissed_git_imports (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    branch_ref TEXT NOT NULL,
    generation_seq INTEGER NOT NULL,
    dismissed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    PRIMARY KEY(project_id, branch_ref, generation_seq)
);
