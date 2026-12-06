-- Sky Layer 4, slice 4i (4-Q122): forward-only retirement of legacy-only
-- knowledge tables and runtime_settings keys.
--
-- Historical tables that keep live consumers or user history remain intact:
-- - `learning_runs` (4-Q121 R6: optional post-Done advisory Learning report)
-- - `brownfield_source_cache` (V14), `brownfield_frontier`, `brownfield_frontier_state`,
--   `brownfield_refresh_queue` (V16), `brownfield_edges`, `brownfield_symbols`,
--   `brownfield_resolution_state` (V17) (4-Q121 R2: live code-structure graph)
-- - `cli_agent_configs`, `terminal_slots`, `terminal_runs` (V54 CHECK keeps
--   `documentation_reconciler` so existing user rows remain readable; 4-Q118, 4-Q122)

-- V4 / V13: legacy per-note embeddings (12.2)
DROP TABLE IF EXISTS workspace_note_embeddings;
DROP TABLE IF EXISTS embedding_deltas;
DROP TABLE IF EXISTS embedding_sync_state;

-- V15: legacy brownfield component notes and opportunistic LLM enrichment (12.4)
DROP TABLE IF EXISTS brownfield_component_sources;
DROP TABLE IF EXISTS brownfield_component_notes;
DROP TABLE IF EXISTS brownfield_enrichment_runs;

-- V19: legacy context retrieval telemetry and Learning graph proposals (12.3)
DROP TABLE IF EXISTS learning_context_assessments;
DROP TABLE IF EXISTS learning_graph_proposals;
DROP TABLE IF EXISTS context_retrieval_items;
DROP TABLE IF EXISTS context_retrieval_runs;

-- V54: legacy M5 documentation reconciliation and drift signals (12.5)
DROP TABLE IF EXISTS doc_reconciliation_proposals;
DROP TABLE IF EXISTS doc_drift_signals;
DROP TABLE IF EXISTS doc_reconciliation_baselines;
DROP TABLE IF EXISTS doc_reconciliation_blobs;
DROP TABLE IF EXISTS doc_reconciliation_scans;
DROP TABLE IF EXISTS doc_reconciliation_pulsations;

-- Retired runtime_settings keys no longer read by host or UI (12.1-12.4)
DELETE FROM runtime_settings
WHERE key IN (
  'runtime.max_context_files',
  'runtime.context_strategy',
  'runtime.embedding_enabled',
  'runtime.embedding_provider',
  'runtime.embedding_model',
  'runtime.embedding_top_k',
  'runtime.adaptive_context_mode',
  'runtime.dynamic_context_policy_v1',
  'orchestration.learning_refinement_mode',
  'brownfield_llm_budget',
  'brownfield_expansion_radius'
);
