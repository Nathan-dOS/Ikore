CREATE TABLE sky_events (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    branch_ref TEXT NOT NULL,
    generation_seq INTEGER NOT NULL,
    event TEXT NOT NULL CHECK(event IN ('stars.stale', 'stars.quarantined')),
    head_oid TEXT NOT NULL,
    envelope_json TEXT NOT NULL CHECK(json_valid(envelope_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    PRIMARY KEY(project_id, branch_ref, generation_seq, event)
);
