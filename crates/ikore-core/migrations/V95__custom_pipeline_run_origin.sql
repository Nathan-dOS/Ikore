-- Feature 28 Layer 2 post-review (G7): persist execution origin on custom_pipeline_runs
-- ('developer' for manual clicks vs 'background' for event/scheduled triggers) and
-- always_foreground flag on custom_pipelines (N78, N153).
-- Strictly additive migration: existing rows default to 'developer' / 0 and user_version stays 1.
ALTER TABLE custom_pipeline_runs ADD COLUMN origin TEXT NOT NULL DEFAULT 'developer';
ALTER TABLE custom_pipelines ADD COLUMN always_foreground INTEGER NOT NULL DEFAULT 0;
