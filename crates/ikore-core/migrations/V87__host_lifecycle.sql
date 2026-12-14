-- Additive. user_version tracks incompatible file changes, not refinery versions.
CREATE TABLE host_disk_usage (
    seq INTEGER PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline TEXT NOT NULL,
    execution TEXT NOT NULL,
    volume TEXT NOT NULL,
    start_free INTEGER NOT NULL,
    end_free INTEGER,
    UNIQUE(project_id, execution, volume)
);
CREATE INDEX host_disk_forecast ON host_disk_usage(project_id, pipeline, volume, seq DESC);
CREATE TABLE host_cleanup (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    recipe TEXT NOT NULL,
    threshold INTEGER NOT NULL,
    measured_at INTEGER,
    measured_bytes INTEGER
);
CREATE TABLE host_owned_files (
    relative_path TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline TEXT NOT NULL,
    execution TEXT NOT NULL,
    category TEXT NOT NULL CHECK(category IN ('temp','cache')),
    sha256 TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    last_used INTEGER NOT NULL
);
CREATE TABLE host_pauses (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    execution TEXT PRIMARY KEY,
    reason TEXT NOT NULL,
    volume TEXT NOT NULL
);
