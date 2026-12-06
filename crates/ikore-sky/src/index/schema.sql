CREATE TABLE IF NOT EXISTS sky_generations (
    generation_seq INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL,
    branch_ref TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    format_version INTEGER NOT NULL,
    model TEXT NOT NULL,
    model_digest TEXT NOT NULL,
    sanitization_policy_version TEXT NOT NULL,
    source_root TEXT,
    state TEXT NOT NULL CHECK(state IN ('active','stale')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE UNIQUE INDEX IF NOT EXISTS sky_active_branch
    ON sky_generations(project_id, branch_ref) WHERE state = 'active';

CREATE TABLE IF NOT EXISTS sky_generation_causes (
    generation_seq INTEGER PRIMARY KEY REFERENCES sky_generations(generation_seq) ON DELETE CASCADE,
    previous_generation_seq INTEGER,
    cause_json TEXT NOT NULL CHECK(json_valid(cause_json))
);

CREATE TABLE IF NOT EXISTS constellations (
    row_id INTEGER PRIMARY KEY,
    id TEXT NOT NULL,
    path TEXT NOT NULL,
    type TEXT NOT NULL,
    title TEXT NOT NULL,
    hash TEXT NOT NULL,
    region TEXT,
    section_bases_json TEXT NOT NULL,
    embedding_text TEXT,
    cache_key_sha256 TEXT,
    branch_ref TEXT NOT NULL,
    from_generation INTEGER NOT NULL,
    to_generation INTEGER,
    UNIQUE(branch_ref, id, from_generation)
);

CREATE TABLE IF NOT EXISTS stars (
    row_id INTEGER PRIMARY KEY,
    id TEXT NOT NULL,
    constellation_id TEXT NOT NULL,
    heading TEXT,
    kind TEXT,
    text TEXT,
    text_hash TEXT,
    base TEXT,
    state TEXT NOT NULL CHECK(state IN ('verified','unverified','pending','stale','quarantined','tombstone')),
    author TEXT,
    origin_pulse TEXT,
    last_pulse TEXT,
    embedding_text TEXT,
    cache_key_sha256 TEXT,
    branch_ref TEXT NOT NULL,
    from_generation INTEGER NOT NULL,
    to_generation INTEGER,
    UNIQUE(branch_ref, id, from_generation)
);
CREATE INDEX IF NOT EXISTS stars_by_constellation ON stars(branch_ref, constellation_id, from_generation, to_generation);

CREATE TABLE IF NOT EXISTS star_coordinates (
    star_row_id INTEGER NOT NULL REFERENCES stars(row_id) ON DELETE CASCADE,
    star_id TEXT NOT NULL,
    role TEXT NOT NULL CHECK(role IN ('primary','also')),
    ordinal INTEGER NOT NULL,
    path TEXT,
    symbol TEXT,
    resolved_symbol TEXT,
    pending_symbol_update INTEGER NOT NULL DEFAULT 0,
    fp TEXT,
    state TEXT NOT NULL,
    line INTEGER,
    verified_at_commit TEXT,
    from_generation INTEGER NOT NULL,
    to_generation INTEGER,
    PRIMARY KEY(star_row_id, role, ordinal)
);

CREATE TABLE IF NOT EXISTS lines (
    row_id INTEGER PRIMARY KEY,
    source_constellation TEXT NOT NULL,
    source_star TEXT,
    target_constellation TEXT NOT NULL,
    type TEXT NOT NULL,
    branch_ref TEXT NOT NULL,
    from_generation INTEGER NOT NULL,
    to_generation INTEGER
);
CREATE INDEX IF NOT EXISTS sky_lines_by_source ON lines(branch_ref, source_constellation, from_generation, to_generation);

CREATE TABLE IF NOT EXISTS constellation_embeddings (
    id TEXT NOT NULL,
    model TEXT NOT NULL,
    model_digest TEXT NOT NULL,
    cache_key_sha256 TEXT NOT NULL,
    vector BLOB NOT NULL,
    PRIMARY KEY(id, cache_key_sha256)
);

CREATE TABLE IF NOT EXISTS star_embeddings (
    id TEXT NOT NULL,
    model TEXT NOT NULL,
    model_digest TEXT NOT NULL,
    cache_key_sha256 TEXT NOT NULL,
    vector BLOB NOT NULL,
    PRIMARY KEY(id, cache_key_sha256)
);

CREATE VIRTUAL TABLE IF NOT EXISTS stars_fts USING fts5(title, heading, text, tokenize = 'unicode61');

CREATE TABLE IF NOT EXISTS sky_metrics (
    generation_seq INTEGER PRIMARY KEY REFERENCES sky_generations(generation_seq) ON DELETE CASCADE,
    constellations INTEGER NOT NULL,
    searchable_stars INTEGER NOT NULL,
    unique_lines INTEGER NOT NULL,
    files_by_language TEXT NOT NULL,
    lines_by_language TEXT NOT NULL,
    public_symbols INTEGER NOT NULL,
    mean_degree REAL NOT NULL,
    median_degree INTEGER NOT NULL,
    p95_degree INTEGER NOT NULL,
    max_degree INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sky_public_symbols (
    row_id INTEGER PRIMARY KEY,
    path TEXT NOT NULL,
    locator TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    region TEXT NOT NULL,
    branch_ref TEXT NOT NULL,
    from_generation INTEGER NOT NULL,
    to_generation INTEGER
);
CREATE INDEX IF NOT EXISTS sky_public_symbols_by_branch
    ON sky_public_symbols(branch_ref, from_generation, to_generation);

CREATE UNIQUE INDEX IF NOT EXISTS live_constellation_id ON constellations(branch_ref, id)
    WHERE to_generation IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS live_constellation_path ON constellations(branch_ref, path)
    WHERE to_generation IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS live_star_id ON stars(branch_ref, id)
    WHERE to_generation IS NULL;

CREATE TABLE IF NOT EXISTS sky_git_import_reports (
    report_id INTEGER PRIMARY KEY AUTOINCREMENT,
    generation_seq INTEGER NOT NULL REFERENCES sky_generations(generation_seq) ON DELETE CASCADE,
    commit_oid TEXT,
    git_author TEXT NOT NULL,
    declared_publication_ids_json TEXT NOT NULL CHECK(json_valid(declared_publication_ids_json)),
    accepted_stars_json TEXT NOT NULL CHECK(json_valid(accepted_stars_json)),
    quarantined_stars_json TEXT NOT NULL CHECK(json_valid(quarantined_stars_json)),
    actions_json TEXT NOT NULL CHECK(json_valid(actions_json)),
    notice_message TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE INDEX IF NOT EXISTS sky_git_import_reports_by_generation
    ON sky_git_import_reports(generation_seq);
