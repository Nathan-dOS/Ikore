CREATE TABLE sky_publication_receipts (
    publication_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    branch_ref TEXT NOT NULL,
    base_oid TEXT NOT NULL,
    path_blobs_json TEXT NOT NULL CHECK(json_valid(path_blobs_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    bound_commit_oid TEXT,
    bound_at TEXT
);

CREATE INDEX idx_sky_publication_receipts_project_branch
    ON sky_publication_receipts(project_id, branch_ref);

CREATE TABLE sky_human_edit_state (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    checkout_key TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    state_json TEXT NOT NULL CHECK(json_valid(state_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    PRIMARY KEY(project_id, checkout_key, head_oid)
);
