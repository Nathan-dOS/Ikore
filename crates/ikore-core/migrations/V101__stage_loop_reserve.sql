-- Feature 28 Sublayer 3B (F28-Q57, option a): the return loop of the default `Implementação`
-- pipeline gets its own bounded reserve in the stage budget. A stage account may hold a loop
-- reserve: how many automatic rounds each unit may take and the output and prompt allowance
-- every round of the stage shares. A loop round is an ordinary invocation reservation (pool
-- `extra`, so the existing constraint holds) marked here; it never counts against the extra pool
-- that pays transport retries and availability fallback. Nothing renews on Retry: a Retry
-- generation shares the account.
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS stage_budget_loop_reserves (
    budget_account_id TEXT PRIMARY KEY REFERENCES stage_budget_accounts(id) ON DELETE CASCADE,
    rounds_per_unit INTEGER NOT NULL CHECK (rounds_per_unit BETWEEN 1 AND 3),
    output_token_limit INTEGER NOT NULL CHECK (output_token_limit > 0),
    prompt_char_limit INTEGER NOT NULL CHECK (prompt_char_limit > 0),
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS stage_loop_reservations (
    reservation_id TEXT PRIMARY KEY REFERENCES stage_invocation_reservations(id) ON DELETE CASCADE,
    budget_account_id TEXT NOT NULL REFERENCES stage_budget_accounts(id) ON DELETE CASCADE,
    logical_unit_key TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_stage_loop_reservations_unit
    ON stage_loop_reservations(budget_account_id, logical_unit_key);
