# Create feature with stories and corrective revisions (2026-12-19)

Feature 28, sublayer 3F, cut 3. This closes the corrective entry of I72. The initial text and
Companion note entries remain covered by [cut 1](f28-3f-create-feature-r1-2026-12-19.md).
Independent plan review follows [cut 2](f28-3f-create-feature-r2-2026-12-19.md).
This cut adds no model calls to a standard creation. A corrective creation bypasses Amber.

## Observable contract

- A new brief carries stories, a priority-one MVP, independent tests, Given / When / Then
  scenarios, edge cases, outcome measures and technical direction. Only a verbatim human line or
  answer may appear as developer input. A post-use indicator carries no acceptance criterion.
  The host checks every story reference before presenting the plan and again at approval.
- The three seed forms share one persistence service. A correction targets an approved, published
  delivery awaiting review. Compass receives the frozen approved brief as version one and the
  missing obligations. The original outcome, verification and story links survive a correction.
  Replaying a request returns its own journey, even after a later delivery. A subsequent review
  names its source revision through `start_corrective_revision`.
- The wave node suggests, never schedules. It considers only vertices whose predecessors have
  been selected, then foundation, priority and original order. A singleton above budget exposes
  its deficit. The developer still selects work and the normal admission check is authoritative.
- Publication of the new revision binds real work task ids to plan ids. The batch projection and
  composed Specification can identify the independent test and technical direction for a task.
  The delivered task, checkpoint evidence, original decision and publication remain readable.
- V112 adds correction, draft assessment, resolution and approval receipt tables. V110's original
  creation key stays unique. The corrective row has its own key and a foreign key to the exact
  feature revision. No original feature id, receipt or historical artifact is reassigned.
  The upgrade fixture installs V111 with a populated journey, interrupts DDL, reopens twice and
  checks the ledger and user version.

## Offline rehearsal

Use the same three frozen requests, answers and profile order as cut 1. Compare the nine planned
creation runs per version with the pre-Forge control. Record independent-test coverage, valid
links, unverified indicators mislabeled as proof, requests for paths, suggested versus refused
batches and missing evidence only when observed. Keep the corrective replay as a separate
diagnostic. Do not count a simulated delivery as measured convergence. All tests here use
temporary projects and local fixtures. No provider, account or model quota was used.

## Tests and regression checks

| Entry point | Named assertion |
|---|---|
| Amber returns a malformed delivery | `story_contract_rejects_broken_scenarios_and_unknown_plan_links_before_cards` and `excessive_story_bytes_fail_at_amber_before_a_plan_is_requested` |
| Publication and composed Specification | `approved_story_reaches_the_revision_disk_and_specification_projection` and `identical_descriptions_still_dispatch_the_selected_story_by_uuid` |
| Direct entry to Compass, immutable base, concurrent start and new task | `corrective_revision_starts_at_compass_and_keeps_delivered_work_and_evidence_after_ready` |
| A missing subset of a cross-story measure | `partial_correction_covers_only_the_original_links_for_each_measure` |
| Blocking model assessment scoped to a draft | `corrective_conflict_requires_a_reason_for_the_exact_assessment_and_leaves_base_untouched` |
| Failed publication, direct dispatch and restart | `corrective_publication_recovers_once_and_cannot_be_cancelled_after_approval` |
| Archive and latest revision check | `corrective_revision_archive_and_stale_approval_preserve_the_source` |
| Independent worker, real CLI fixture and restart | `corrective_revision_reuses_the_approved_brief_on_the_worker_after_reopen` |
| Foundation, precedence, priority, V3 and V4 capacity | `story_batches_put_foundation_first_then_ready_priority_and_expose_an_oversize_task` |
| Exact threshold versus the actual admission preview | `same_story_tasks_share_one_batch_to_the_exact_admission_boundary` |
| Legacy manual edits and V111 | `story_scope_is_validated_when_revising_from_the_legacy_forge`, `storyless_legacy_json_roundtrips_without_inventing_a_story_or_link` and `populated_v111_upgrade_preserves_legacy_approvals_and_rollback_reopens_once` |

The initial host accepted the broken brief after only the additive DTOs were introduced.
The test failed with `not rejected` (strict, exit 100). An independent review then found
additional gaps in draft identity, partial coverage, attribution, task binding, dispatch,
the composed prompt and the evidence fixture. The checks above exercise the corrections.
They use a typed proof joined to an approved integration checkpoint, including job and generation.

## Negative controls

For each row, list and run the exact test in `--workspace --lib` with nextest's
`test(=<fully qualified name>)` filter and `--profile strict` for the run. The common
prefix is `persistence_service::forge_creation::tests::story_tests::`. Each run failed at
the indicated assertion (exit 100, one test). Each file was restored and its SHA-256
checked before the next change.

| Temporary change | Test suffix | Observed failure |
|---|---|---|
| Remove the story checks | `story_contract_rejects_broken_scenarios_and_unknown_plan_links_before_cards` | `not rejected`, malformed scenario accepted |
| Allow a change in an approved obligation | `corrective_revision_starts_at_compass_and_keeps_delivered_work_and_evidence_after_ready` | `not rejected`, replaced description accepted |
| Reuse the delivered task on matching titles | `corrective_revision_starts_at_compass_and_keeps_delivered_work_and_evidence_after_ready` | `new work gets a fresh id` |
| Treat all vertices as ready | `story_batches_put_foundation_first_then_ready_priority_and_expose_an_oversize_task` | `early` preceded `bridge` |
| Drop the capacity check on append | `same_story_tasks_share_one_batch_to_the_exact_admission_boundary` | One batch when two were required |
| Skip the ready check at dispatch | `corrective_publication_recovers_once_and_cannot_be_cancelled_after_approval` | `unwrap_err()` received a planning pulsation |

## Validation on Windows

The first full run stopped at Clippy. Two imports were left in the parent module
after moving the story implementation. They were removed or moved to the test module.
The next run used four nextest workers. Formatting, the independent crate boundary
check, Clippy with warnings denied, and the full suite passed. Nextest ran 3,828 tests
with 0 final failures, 7 slow, 2 requiring a retry and 33 skipped. All 7 doctests passed.

| Retry in the full run | First failure | Strict rerun | Strict under load |
|---|---|---|---|
| `official_adapters_capture_and_resume_the_exact_native_session` | Five-second status wait expired at `cli_executor.rs:319` | 1/1 | 7/7 together |
| `the_integrator_receives_the_rule_the_delivery_broke` | Sky index unavailable during fixture setup at `f28_architecture_close_e2e.rs:57` | 1/1 | 7/7 together |

Both first failures preceded any story handling. The second failure occurred in
`ensure_project`, before the fixture inserted its rule. The load selection included
both cases and all five tests in `f28_create_feature_e2e`. The isolated and load
runs used the exact test names with `--profile strict` and no retries. No timeout,
retry setting, gate or test expectation changed to obtain those results.

The focused selection passed 76/76 before and after the negative controls. To reproduce
the final pass from the repository root on Windows, set `NEXTEST_TEST_THREADS=4`.

```powershell
$f='test(forge_creation::) | test(forge::tests::) | binary(~f28_create_feature) | test(approve_feature) | test(apply_approval_is_idempotent) | test(triage_analysis_never_recreates_tasks)'
cargo nextest list --locked --workspace --lib --test f28_create_feature_e2e --test f28_create_feature_upgrade --test f28_create_feature_prumo_upgrade --test f28_create_feature_stories_upgrade -E $f
cargo nextest run --locked --workspace --lib --test f28_create_feature_e2e --test f28_create_feature_upgrade --test f28_create_feature_prumo_upgrade --test f28_create_feature_stories_upgrade --profile strict --no-fail-fast -E $f
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/check-crate-boundaries.ps1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/test-tier.ps1 -Tier full
```
