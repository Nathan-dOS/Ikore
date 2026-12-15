-- Feature 28 Sublayer 2A: unified multi-project admission, job origin priority,
-- optional per-project CLI caps, and incompatible `runtime_slots` shape change (I21).

CREATE TABLE runtime_slots_v91 (
  token TEXT PRIMARY KEY,
  job_class TEXT NOT NULL CHECK(job_class IN ('main','background')),
  project_id TEXT REFERENCES projects(id),
  job_id TEXT REFERENCES jobs(id),
  acquired_at TEXT NOT NULL
);

INSERT INTO runtime_slots_v91(token, job_class, project_id, job_id, acquired_at)
SELECT token, job_class, project_id, job_id, acquired_at FROM runtime_slots;

DROP TABLE runtime_slots;
ALTER TABLE runtime_slots_v91 RENAME TO runtime_slots;

CREATE INDEX idx_runtime_slots_class_project ON runtime_slots(job_class, project_id);
CREATE INDEX idx_runtime_slots_job ON runtime_slots(job_id);

-- Job origin distinguishes developer-triggered work from background work (N78, N153).
-- Existing rows default to 'developer'; background jobs are backfilled to 'background'.
ALTER TABLE jobs ADD COLUMN origin TEXT NOT NULL DEFAULT 'developer' CHECK(origin IN ('developer','background'));
UPDATE jobs
   SET origin = 'background'
 WHERE job_class = 'background'
    OR kind IN ('prepare_context', 'learning', 'brownfield_map', 'brownfield_resolve');

-- Optional per-project CLI cap so one project cannot occupy every global slot (N78).
CREATE TABLE project_cli_limits (
  project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
  max_concurrent_clis INTEGER NOT NULL CHECK(max_concurrent_clis > 0),
  updated_at TEXT NOT NULL
);

-- Incompatible shape change (`runtime_slots` dropped `job_class TEXT PRIMARY KEY`):
-- bump `user_version` to 1 (`ikore_terminal::history::FORMAT = 1`) so older builds open read-only (I21).
PRAGMA user_version = 1;
