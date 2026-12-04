CREATE TABLE sky_search_traces (
    id INTEGER PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    execution_id TEXT NOT NULL,
    query_index INTEGER NOT NULL CHECK(query_index >= 0),
    query_type TEXT NOT NULL CHECK(query_type IN (
        'project', 'feature', 'stage', 'kind', 'language', 'docs', 'symbol', 'path', 'recent'
    )),
    head_oid TEXT NOT NULL,
    model_digest TEXT NOT NULL,
    sources_json TEXT CHECK(sources_json IS NULL OR json_valid(sources_json)),
    branch_ref TEXT,
    generation_seq INTEGER,
    strategies_json TEXT CHECK(strategies_json IS NULL OR json_valid(strategies_json)),
    metrics_json TEXT CHECK(metrics_json IS NULL OR json_valid(metrics_json)),
    parameters_json TEXT CHECK(parameters_json IS NULL OR json_valid(parameters_json)),
    seeds_count INTEGER,
    expanded_count INTEGER,
    before_cuts INTEGER,
    after_cuts INTEGER,
    degraded TEXT,
    truncated INTEGER NOT NULL DEFAULT 0 CHECK(truncated IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
