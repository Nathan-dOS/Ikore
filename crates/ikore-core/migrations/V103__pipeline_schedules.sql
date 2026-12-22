-- Feature 28 Sublayer 3D: scheduled repository pipelines (N125, F28-Q48). Each schedule keeps
-- the time zone chosen when it was first seen, so moving the computer to another zone does not
-- move it, and the next occurrence it waits for. Each occurrence is recorded once: started,
-- skipped by its precheck, missed past its tolerance, or refused (the pipeline is not runnable).
-- A started occurrence is also the notification the developer gets when a scheduled run begins.
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS pipeline_schedules (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id TEXT NOT NULL,
    time_zone TEXT NOT NULL,
    schedule_json TEXT NOT NULL CHECK (json_valid(schedule_json)),
    next_due_utc TEXT NOT NULL,
    -- 0 while the pipeline is not active or not scheduled: the zone stays for its return.
    live INTEGER NOT NULL DEFAULT 1 CHECK (live IN (0, 1)),
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, pipeline_id)
);

CREATE TABLE IF NOT EXISTS pipeline_schedule_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id TEXT NOT NULL,
    occurrence_utc TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('due', 'started', 'skipped', 'missed', 'refused')),
    execution_id TEXT,
    detail TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (project_id, pipeline_id, occurrence_utc)
);
