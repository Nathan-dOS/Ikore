# Feature 28 Sublayers 3A and 3B — Repository Pipeline Files, Graph Engine and Return Loop (2026-12-17)

Date: 2026-12-17
Branches: `feat/f28-camada-3-a` (PRs #62 and #63, merged into `feat/f28-camada-3`) and `feat/f28-camada-3-b`
Scope: `I20` (strict YAML), the repository pipeline registry, graph engine, live edits, generic agents and legacy conversion (3A); the host-controlled return loop `N213`–`N220`, protected check files `N216`, session mode `N219`/`F28-Q45` and the CLI failure reactions `N41` for repository agents (3B).

All evidence below comes from the default test suite: no network, keyring, provider or real model. CLIs and repository check commands are played by `cli_fixture` on PATH.

## Gates

| Revision | Command | Result |
|---|---|---|
| `4a7c3dd` (3A with the review fixes) | `scripts/check-crate-boundaries.ps1`; `$env:NEXTEST_TEST_THREADS='4'; scripts/test-tier.ps1 -Tier full` | boundaries ok; 3,585 passed, 0 failed, 33 skipped; 1 flaky outside the change (`terminals::tests::a_stale_snapshot_with_the_backend_available_launches_at_once_and_rescans_once`, passes under `--profile strict`) |
| `4a7c3dd` | CI of PR #63 (run `50087009489`) | 10/10 jobs green, including Linux headless Docker and the three Windows shards |
| 3B (see the commit that adds this file) | same commands | recorded in the commit message and the sublayer report |

## What the tests distinguish

| Requirement | Test | Counter-proof (rule disabled, test fails) |
|---|---|---|
| A duplicate key is refused at the second key's line, at any depth (`I20`) | `pipeline_files::tests` strict reader suite | detection off: serde reports only the whole mapping |
| Agents never write a pipeline definition, by any path spelling | `definition_folder_is_recognised_by_any_spelling` (uses the volume's 8.3 names) | text-only guard: fails on `IKORE~1\PIPELI~1` |
| Artifacts reach only declared recipients with mixed links (`N15`) | `untyped_recipients_never_receive_an_artifact` | untyped detection off |
| `queue`/`cancel_previous` count interrupted executions | `queue_and_cancel_previous_count_an_interrupted_execution` | `interrupted` dropped from the active set |
| An event never starts a revision changed after the listeners were read | `an_external_widening_launches_nothing_until_confirmed_then_runs_once_per_event` | no re-read inside the dispatch transaction |
| Invalid artifact goes back to the agent, two automatic rounds, then a pause with three actions (`N214`, `N217`, `N218`) | `an_invalid_artifact_goes_back_twice_then_pauses_for_the_developer`; E2E `an_invalid_artifact_returns_to_its_agent_in_a_new_session_and_then_passes` | automatic rounds off |
| A reviewer linked back to its author returns its opinion (`N214`) | `a_rejecting_reviewer_sends_its_opinion_back_and_reviews_the_new_attempt`; E2E `a_rejecting_reviewer_returns_its_opinion_to_the_author_until_it_passes` | — |
| A failed host check returns; trying to weaken a protected test fails the round and keeps it intact (`N216`, `I53`) | E2E `a_failed_check_returns_and_weakening_a_protected_test_fails_the_round` (real bridge, real `checker` process) | attempt detection off: the round passes |
| A protected test rewritten by an approved command (outside the bridge) fails the round, the original is put back and the round's version is kept in the app's data (`N216`, `I53`) | E2E `a_test_rewritten_by_a_command_during_a_round_is_put_back_and_kept_aside` | restoration off: the test keeps the rewritten bytes |
| An operational fault in the `Implementação` is a transport retry from the extra pool and spends no return round (`I59`) | `an_operational_fault_is_retried_from_the_extra_pool_and_spends_no_round` | — |
| Same session only where the CLI really resumes (`N219`, `I54`, `F28-Q45`) | `a_round_resumes_only_a_cli_that_really_resumes_and_otherwise_starts_new` | — |
| Quota waits for its reset; a crash retries once; context full, expired login or spent time limit pause (`N41`, `N43`) | `the_cli_failure_reactions_drawn_on_the_agent` | single-retry and quota hold off |
| A contested blocking finding goes to the developer with both sides and spends no round (`N299`); an uncontested one still spends a round | `a_contested_finding_goes_to_the_developer_without_spending_a_round`, `an_uncontested_blocking_finding_still_spends_a_round` | contest detection off: the first test fails |
| A limit of 3 makes the third round automatic; a reviewer that always rejects cannot loop forever | `a_limit_of_three_makes_the_third_round_automatic_and_a_reviewer_never_loops_forever` | — |
| The failure excerpt stays bounded on a 50,000-line test log (`N215`) | `pipeline_files::digest` tests | — |
| `Implementação`: two automatic rounds from the stage's own loop reserve, never the extra pool, then a pause that offers Retry (`N217`, `N218`, `F28-Q57`) | `f28_implementation_loop`; `composition::budget::tests` | one round per unit: the end-to-end test fails |
| Plans frozen before the loop reserve keep their bytes, hash and single correction | `a_plan_frozen_before_the_loop_reserve_keeps_its_bytes_and_its_single_correction` | — |
| The trust layers show the loop reserve and count its exhaustion | `a_stage_that_spent_its_repair_budget_is_a_guardrails_issue` (updated: the rounds now draw the loop reserve) | — |

## Review of the 3B diff

A clean-context review of `d9a1912..9a081b0` reported twelve findings. They are fixed in the follow-up commit on the same branch, with these tests (four counter-proofs run, rule disabled → test fails):

| Finding | Test |
|---|---|
| Protected files were only checked when the round answered normally | `a_round_that_ends_in_a_failure_still_puts_the_protected_files_back` (counter-proof) |
| A round killed with the app lost its guard and its round record | `a_round_killed_with_the_app_is_checked_on_recovery_and_resumes_as_the_same_round` (counter-proof); the guard is now written before the round and the originals are copied beside the app data |
| An exhausted reviewer rejection let the reviewer's successors run | `an_exhausted_reviewer_rejection_holds_what_comes_after_the_reviewer` (counter-proof) |
| An unreadable reviewer verdict let the work through | `an_unreadable_verdict_pauses_instead_of_letting_the_work_through` (counter-proof) |
| Executions could stay running or take decisions after they ended | same tests plus `decisions_after_the_end_are_refused_and_failure_waits_are_bounded` |
| Edit and approve on a contested finding re-reviewed and duplicated artifacts | `a_contested_finding_goes_to_the_developer_without_spending_a_round`, `a_contested_pause_then_one_more_round_carries_the_reviewer_opinion` |
| Earlier rejected outputs reached the next agents | `an_exhausted_reviewer_rejection_holds_what_comes_after_the_reviewer` (one artifact in the reviewer's context) |
| A developer's own save of a protected file was undone and charged to the agent | `a_developer_edit_saved_in_the_app_during_a_round_is_theirs` |
| Crash and quota waits could alternate without a bound | `decisions_after_the_end_are_refused_and_failure_waits_are_bounded` |
| A Retry of a stage frozen before the reserve froze a plan that claimed one; loop rounds counted as extra in convergence; the old-plan test was tautological | `a_plan_frozen_before_the_loop_reserve_keeps_its_bytes_and_its_single_correction` now parses a stored budget byte for byte |
| The bridge matched protected patterns on the literal path only | protected writes also match the path as the file system spells it (8.3 names, case) |

## Limits

- The excerpt bounds (`MAX_DIGEST_LINES = 80`, `MAX_DIGEST_BYTES = 16 KiB`, 400 bytes per line, 20 failed tests) are protection limits. Whether they hold enough information for a real model to fix the failure needs model runs, which are part of the single measurement request of Layer 3.
- External MCP servers are not yet delivered to a repository agent's CLI; such an agent is refused with an explicit reason.
