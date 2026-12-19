-- Feature 28 3F cut 2 (Prumo, I66, I9, N250, N309, N121): strictly additive tables for
-- independent plan reviews, per-card "why" caveats, N121 delivered card-note digests, and
-- I9 quality-checklist durable flags. Existing V110 tables are never altered.

CREATE TABLE IF NOT EXISTS forge_creation_plan_reviews (
    id TEXT PRIMARY KEY,
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    plan_version INTEGER NOT NULL CHECK (plan_version >= 1),
    review_version INTEGER NOT NULL CHECK (review_version >= 1),
    node_run_id TEXT,
    verdict TEXT NOT NULL CHECK (verdict IN ('ok', 'caveat', 'problem')),
    summary TEXT NOT NULL,
    review_json TEXT NOT NULL CHECK (json_valid(review_json)),
    created_at TEXT NOT NULL,
    UNIQUE (creation_id, plan_version, review_version)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_forge_creation_plan_reviews_run
    ON forge_creation_plan_reviews(node_run_id)
    WHERE node_run_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS forge_creation_plan_review_notes (
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    plan_version INTEGER NOT NULL CHECK (plan_version >= 1),
    review_version INTEGER NOT NULL CHECK (review_version >= 1),
    target_kind TEXT NOT NULL CHECK (target_kind IN ('criterion', 'task', 'gap')),
    target_id TEXT NOT NULL,
    verdict TEXT NOT NULL CHECK (verdict IN ('ok', 'caveat', 'problem')),
    why_line TEXT NOT NULL,
    PRIMARY KEY (creation_id, plan_version, review_version, target_kind, target_id, why_line)
);

CREATE TABLE IF NOT EXISTS forge_creation_card_note_deliveries (
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    card_id TEXT NOT NULL,
    sent_note_sha256 TEXT NOT NULL,
    sent_for_plan_version INTEGER NOT NULL CHECK (sent_for_plan_version >= 1),
    sent_at TEXT NOT NULL,
    PRIMARY KEY (creation_id, card_id)
);

CREATE TABLE IF NOT EXISTS forge_creation_checklist_flags (
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    plan_version INTEGER NOT NULL CHECK (plan_version >= 1),
    item_id TEXT NOT NULL,
    flagged INTEGER NOT NULL DEFAULT 1 CHECK (flagged IN (0, 1)),
    answer TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (creation_id, plan_version, item_id)
);
