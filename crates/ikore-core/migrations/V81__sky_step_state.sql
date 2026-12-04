-- Sky (4e, FD2, 4-Q55): the state of a paused agent step, restored when it resumes.
-- Holds the query count, prepared proposals, bounded replay entries, and F8 counts.
-- Never the execution token: a resumed step receives a new one.
CREATE TABLE sky_step_state (
    execution_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    state_json TEXT NOT NULL CHECK(json_valid(state_json)),
    paused_at TEXT NOT NULL
);
CREATE INDEX idx_sky_step_state_project ON sky_step_state(project_id);

-- Sky (4e, 1b-Q2): the Companion reads the Sky by default; a project can turn it off.
CREATE TABLE sky_project_settings (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    companion_sky_enabled INTEGER NOT NULL DEFAULT 1 CHECK(companion_sky_enabled IN (0, 1))
);
