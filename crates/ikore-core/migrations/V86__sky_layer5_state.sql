-- Sky Layer 5 (5-Q12, 4-Q104, 4-Q115): durable base_changed pause state and persistent red banners.
ALTER TABLE sky_step_state ADD COLUMN pause_reason TEXT;

CREATE TABLE sky_pending_base_changed_pauses (
    target_kind TEXT NOT NULL CHECK(target_kind IN ('job', 'pipeline_run')),
    target_id TEXT NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    reason TEXT NOT NULL DEFAULT 'base_changed',
    diagnostic TEXT NOT NULL,
    requested_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    PRIMARY KEY(target_kind, target_id)
);

CREATE INDEX idx_sky_pending_base_changed_pauses_project
    ON sky_pending_base_changed_pauses(project_id);

CREATE TABLE sky_persistent_red_banners (
    banner_id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    constellation_path TEXT NOT NULL,
    notification_json TEXT NOT NULL CHECK(json_valid(notification_json)),
    incident_revision_hash TEXT NOT NULL,
    primary_star_id TEXT,
    primary_error_code TEXT,
    recorded_at_ms INTEGER NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

CREATE INDEX idx_sky_persistent_red_banners_project
    ON sky_persistent_red_banners(project_id);
