-- V110 has one primary creation per feature. A corrective journey keeps its own key
-- and targets an existing approved revision through this relation. No prior row is
-- relabelled, including the approval, the original creation and its publication.
CREATE TABLE forge_corrective_revisions (
    creation_id TEXT PRIMARY KEY REFERENCES forge_creations(id) ON DELETE CASCADE,
    feature_id TEXT NOT NULL,
    base_revision INTEGER NOT NULL,
    missing_json TEXT NOT NULL CHECK(json_valid(missing_json) AND json_array_length(missing_json)>0),
    published_revision INTEGER CHECK (published_revision = base_revision + 1),
    FOREIGN KEY(feature_id,base_revision) REFERENCES forge_feature_revisions(feature_id,revision) ON DELETE CASCADE,
    UNIQUE(feature_id,published_revision)
);
CREATE INDEX forge_corrections_source ON forge_corrective_revisions(feature_id,base_revision);

-- Assessments of a corrective draft must not replace the original revision's M6 decision.
CREATE TABLE forge_corrective_assessments (
    creation_id TEXT NOT NULL REFERENCES forge_corrective_revisions(creation_id) ON DELETE CASCADE,
    node_run_id TEXT NOT NULL,
    inputs_json TEXT NOT NULL CHECK(json_valid(inputs_json)),
    conflicts_json TEXT NOT NULL CHECK(json_valid(conflicts_json)),
    PRIMARY KEY(creation_id,node_run_id)
);

CREATE TABLE forge_creation_approvals (
    creation_id TEXT PRIMARY KEY REFERENCES forge_creations(id) ON DELETE CASCADE,
    feature_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    receipt_json TEXT CHECK(receipt_json IS NULL OR json_valid(receipt_json)),
    FOREIGN KEY(feature_id,revision) REFERENCES forge_feature_revisions(feature_id,revision) ON DELETE CASCADE,
    UNIQUE(feature_id,revision)
);

CREATE TABLE forge_corrective_resolutions (
    creation_id TEXT NOT NULL REFERENCES forge_corrective_revisions(creation_id) ON DELETE CASCADE,
    assessment_version INTEGER NOT NULL CHECK(assessment_version>0),
    inputs_sha256 TEXT NOT NULL,
    reason TEXT NOT NULL CHECK(length(trim(reason)) BETWEEN 1 AND 400),
    resolved_at TEXT NOT NULL,
    PRIMARY KEY(creation_id,assessment_version)
);
