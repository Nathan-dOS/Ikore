# Feature 28 sublayer 3F, cut 2: Prumo independent plan reviewer (2026-12-19)

Branch `feat/f28-camada-3-f2`, cut from `feat/f28-camada-3` at `88b5c5f`.
Scope: `I66`, `I9` (Feature 24 quality checklist), `N250`, `N253` (Prumo Sky grant), `N255` (independent lighter model), `N121` (per-card notes on `"Ask for another plan"`), `N214`/`N217`/`N218` (return loop and pause), `N299` (contested findings), and `N309` (three mandatory fixed quality questions).

**No real model was called.** Live-model qualification (Prumo rejection rate, catch rate on real bad plans, token/time delta against cut 1 and `I0`) belongs to the single consolidated consumption request (`F28-Q39`, `F28-Q49`). Offline behavior, bad-plan qualification fixtures, independent sessions, cross-round Sky MCP enforcement, `V110 -> V111` in-flight upgrade, and concurrency/state guards are proven with deterministic fixtures and an injected clock.

## What cut 2 delivers

- **`PlanReviewV1` contract and `I9` + `N309` checklist (`ikore-contracts::forge`)**:
  - Typed artifact `PlanReviewV1` with `summary`, `findings: Vec<PlanReviewFindingV1>` (`id`, `targetKind`: `criterion`/`task`/`gap`, `targetId`, `verdict`: `ok`/`caveat`/`problem`, single-line `reason`, `evidenceRefs`), and `checklist: Vec<QualityChecklistItemV1>` (`id`, `question`, `targetRef`, `status`, `fixedQuestion`, `note`).
  - `PlanReviewV1::validate(&FeaturePlanV1)` enforces 5–10 checklist items (`I9`), all three distinct mandatory `N309` fixed questions (`product_entry_point`, `reopen_crash_delete`, `removed_callers`), valid criterion/task/`gap:<topic>` targets, non-empty evidence references on every `caveat`/`problem` finding, cross-set ID uniqueness, single-line reasons without `\r`/`\n`/`\0`, and strict length/cardinality caps (`findings <= 64`, `evidenceRefs <= 16` / `<= 200` chars, `targetId <= 128` chars).
  - Helper methods `has_problems()`, `overall_verdict()`, `caveats_for_target()`, `blocking_items()`, and `problem_opinion()` drive the engine loop, `N299` contest tracking, and per-card `"why"` lines.
- **Prumo node in `builtin:create-feature` (`N250`, `N253`, `N255`, `I74`, `I76`)**:
  - Added independent node `prumo` (`PRUMO`) with its own fresh session (`session_mode: NewSession`), independent lighter model (`CreationModels.prumo` defaulting backward-compatibly to `sextant` for V110 rows), and Compass's read-only Sky scope (`project`, `feature`, `docs`, `kind`, `symbol`, `path`, `read_star`) capped at **3** queries shared across rounds with 0 proposals (`create_feature_prumo_grant`).
  - Wired `COMPASS -> PRUMO` (`plan`), `PRUMO -> COMPASS` (`ReviewerReturnsToAuthor`), `COMPASS -> SEXTANT` (`plan`), and `PRUMO -> SEXTANT` (`plan_review`), keeping `file.input.hidden_from = [COMPASS, PRUMO, SEXTANT]` so raw developer seed text never leaks past the frozen Brief (`N14`/`N250`).
  - Extended `validate_create_feature_contract` (`I74`) to permit at most one `ReviewerReturnsToAuthor` plan reviewer, require it to gate the assessor with a `Forward` link (`plan_reviewer_unwired`), and forbid any reviewer targeting the assessor (`assessor_reviewer_forbidden`).
  - Engine claim gating prevents any downstream node other than the reviewer from running while a reviewed predecessor's reviewer has not delivered its current round.
- **Return loop, pause with `"Proceed with warnings"`, and `"Ask for another plan"` (`N214`, `N217`, `N218`, `N121`, `N299`)**:
  - When `PlanReviewV1::has_problems()` is true, `engine.rs` returns the concise `problem_opinion()` to Compass via the 3B loop (2 automatic rounds), preserves `CONTEST <id>: <evidence>` lines through `settle_plan_in` on `ReviewerRejected` rounds (`N299`), and sets `creation_pause_reason` on `LoopExhausted` or `disagreement`.
  - `proceed_creation_plan_with_warnings` runs in a single `IMMEDIATE` transaction with `command_id` idempotency, strictly requires `require_trigger: Some("reviewer_rejected")`, and re-checks host `I5` critical findings — guaranteeing `"Proceed with warnings"` can **never** bypass a host `I5` critical finding, mandatory decision, or M6 conflict. Unmodified approval skips re-running Prumo and opens K1 carrying the latest Prumo caveats; modified Plan edits in `EditAndApprove` leave Prumo waiting to review the edited version.
  - Caveats feed per-card `"why"` notes (`forge_creation_plan_review_notes`, exposed via `CreationView.plan_card_why` filtered to `criterion`/`task`). Flagging an `I9` checklist item (`flag_creation_checklist_item`) blocks creation approval until resolved (`creation_blockers_in`).
  - `answer_creation_plan` implements `N121`: tracks delivered card-note SHA-256 digests in `forge_creation_card_note_deliveries`, sends only unsent or edited pertinent card notes plus the general note, preserves prior plan versions intact (`creation_plan_version`, `creation_plan_reviews`, `CreationView.plan_versions`), resets Compass and Prumo loops, and re-runs Prumo on the new plan version. Accepting a card or using `"Mudar"` clears stale note digests cleanly.
- **Migration `V111__create_feature_prumo.sql`**: strictly additive tables (`forge_creation_plan_reviews` with partial unique index on `node_run_id`, `forge_creation_plan_review_notes`, `forge_creation_card_note_deliveries`, `forge_creation_checklist_flags`). Existing V110 in-flight 3-agent creations remain readable and runnable without rewriting their frozen graph.

## Qualification fixtures (offline)

- **Four defect classes in three plans + valid control** (`forge_creation::tests::prumo_qualifies_known_bad_plans_enforces_n309_and_feeds_caveats_to_card_why`):
  1. Vague criterion (`"fast"` without measure): Prumo marks `problem` with evidence refs, returns to Compass; host surfaces medium warning alongside Prumo opinion.
  2. Out-of-scope task (unrelated billing task not in Brief): Prumo flags `problem` citing Brief scope; returns to Compass.
  3. Over-budget batch plan (exceeding admission batch limit): Prumo flags `problem` citing batch fit; returns to Compass.
  4. Greenfield without foundation (the same oversized plan has `foundation: false` on a greenfield project): Prumo flags missing foundation; tested both at unit level and end-to-end in the real production automation lane (`f28_create_feature_e2e`).
  5. Valid control plan: Prumo returns `ok`/`caveat` with 5–10 `I9` questions including all three `N309` fixed questions, delivering caveats to card `"why"` lines and advancing cleanly to K1 without spurious returns.

## Verification

- **Clean-context adversarial review**: an independent read-only subagent audited the full cut 2 diff and raised **19 findings** (4 Critical, 6 High, 6 Medium, 3 Low) covering transaction atomicity, `EditAndApprove` routing on Prumo/Compass/Sextant, `V105` `pipeline_exports` upsert columns, `V110` 3-agent in-flight upgrade compatibility, stopped/archived creation guards on settle/step, `N299` `CONTEST` preservation, `N121` card-note digest clearing, `I9` checklist flag validation, and `PlanReviewV1` cardinality/newline/collision bounds. All 19 findings were fixed and covered by tests.
- **Strict targeted tests (`--profile strict`, 0 retries)**: 68/68 passed in 55.8s (unit, bad-plan qualification, `N218` + `"Proceed with warnings"` + `I9` flag blocking, `N121` `"Ask for another plan"` dedup + history, adversarial guards, real automation-lane E2E including Prumo loop + `LoopExhausted` + Sky MCP bridge enforcement (three Prumo queries and a fourth refusal in one turn, Compass split across two rounds) on Windows in `f28_create_feature_e2e`, and `V110 -> V111` in-flight upgrade + interrupted rollback in `f28_create_feature_prumo_upgrade`).
- **Negative controls (3 guards temporarily disabled under `--profile strict`, all 3 failed on their exact proving assertions, then restored)**:
  1. Mandatory `N309` fixed questions loop (`ikore-contracts/src/forge.rs`): `plan_review_enforces_i9_checklist_bounds_n309_fixed_questions_and_valid_targets` failed (`assertion failed: review.validate(&plan).iter().any(|e| e.contains("removed_callers"))`, `EXIT=100`).
  2. `require_trigger: Some("reviewer_rejected")` guard in `proceed_creation_plan_with_warnings` (`create_feature.rs`): `prumo_two_auto_rounds_pause_proceed_with_warnings_never_bypasses_host_criticals_and_i9_flag_blocks` failed (`Proceed with warnings must NEVER bypass host critical I5: Applied`, `EXIT=100`).
  3. `N121` card-note digest deduplication (`create_feature.rs`): `ask_for_another_plan_sends_only_unsent_pertinent_card_notes_keeps_plan_v1_intact_and_reruns_prumo` failed (`unchanged already-sent card note must not be resent (N121)`, `EXIT=100`).
- **Crate boundaries and full tier (`NEXTEST_TEST_THREADS=4 scripts/test-tier.ps1 -Tier full`)**: fmt, crate boundaries and Clippy with warnings denied all exited 0. Nextest ran 3,812 tests with 3,812 passed, 0 failed, 5 flaky, 9 slow and 33 skipped. All 7 doctests passed. Full log `target/test-tier/f28c3-3f-r2-full.log`, report `20261219-135450-full.json`.
- **Strict reruns**. Each of the five tests below passed alone with zero retries. With four threads and the four `f28_create_feature_e2e` tests, all five also passed under load. The sandbox run passed 8/9 because the additional Windows Sky bridge fixture exited 101 at Amber. The identical host run passed 9/9 in 71.230 s, with no code changes or retries. See `target/test-tier/f28c3-3f-r2-strict-load.log` and `f28c3-3f-r2-strict-host.log`. These are local fixture processes. The failure inside the sandbox remains environment-specific in this comparison.
  - `sky_host::human_edit_watcher::tests::app_authored_publication_with_receipt_does_not_become_human_edit`
  - `sky_host::human_edit_watcher::tests::invalid_human_edit_quarantines_only_broken_star_and_queues_plain_english_notification`
  - `claude_run_past_its_output_ceiling_is_killed_and_its_partial_usage_recorded`
  - `canvas_cli_offer_requires_consent_and_publishes_one_localized_drawing_on_all_backends`
  - `claude_haiku_selection_parks_the_pulsation_for_subagent_mismatch_or_missing_identity`

## Measurement protocol (awaiting live-model authorization)

- Runs the same frozen seeds (`F01-small-fit`, `F02-extend-existing`, `F03-greenfield`) plus the 4 bad-plan qualification seeds against `I0` (`64a5059`) and cut 1 (`88b5c5f`) using strongest allowed model (Amber/Compass) and independent lighter model (Prumo/Sextant), plus light-model-all-roles control, recording Prumo catch rate, false-rejection rate, loop rounds, tokens/time delta, and card decision outcomes.
