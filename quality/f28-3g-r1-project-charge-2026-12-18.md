# Feature 28 3G, cut 1: the charge of the whole project (2026-12-18)

Cut 1 of sublayer 3G (`I78`–`I80`): the charge of the whole project the developer chooses, its
zero-token count, the two-batch sample and the estimate, then layer 1 (the skeleton) and layer 2
(the Stars), one commit each. Branch `feat/f28-camada-3-g1`, cut from the Layer 3 integration
branch at `271661e`.

## What changed

- `ikore-contracts::architecture::ChargeEstimateV1`: the counts (eligible files, public symbols
  and those without a Star, Regions, batches, passes of up to 2,000 files, files left out with
  their reason), the measured sample and the estimate of the rest, in separate fields. The quota
  share only appears when a provider reports it.
- `pipeline_files/charge.rs`: the onboarding choice (do not map, little by little, the whole
  project now), "load the rest", the count, the sample of two batches of the Sky Charter (fewer
  when the project is smaller), the confirmation, layer 1 (one Constellation per Region that has
  none, through Sky's own tools) and layer 2 (batches until every public symbol Sky maps has a
  Star). Each finished layer is one commit of its `observatory/` files on the pinned branch, in
  the developer's name, without push. Pause, resume, stop, a token ceiling of its own and a
  quota pass pinned in each batch's definition. The charge yields to a pulsation, pauses when the
  checkout is on another branch or a hook refuses a layer, and goes on after a restart.
- `pipeline_files/actions.rs`: the commit of the 3D commit node is now `commit_paths`, shared
  with the charge (same private index, hooks, `commit-tree` and `update-ref`).
- Migration `V107__project_charge.sql`: new tables only.

## Tests

Focused: `cargo nt --profile strict --no-fail-fast -E 'test(project_charge::) | binary(f28_default_pipelines_e2e)'`.

## Clean-context review

A read-only reviewer read the diff before the PR; every finding with an effect was fixed.

| # | Finding | Fix |
|---|---|---|
| 1 (blocking) | A stop or "Do not map" during a step was overwritten by the step's state change: the charge came back, committed and started batches | Every transition is guarded by the state it leaves and `paused=0`; the layer's commit re-checks the state under the project's Git queue; nothing moves a stopped charge |
| 2 | A batch could start after a stop, and a crash between the chart's start and the batch row left an execution the charge could not see | The batch row is written in the chart's own start transaction, only while the charge runs |
| 3 | The token ceiling also held steps that cost no tokens (finishing the sample, layer 1, the layer 2 commit) | The ceiling is checked only before a batch |
| 4 | A sample whose batches all failed produced an estimate of zero; the duration counted queue time | The sample counts completed batches only (a failed one is retried; two in a row pause); the duration is the agent's run time |
| 5 | A layer committed every changed file under `observatory/`, outside the Git queue | A layer commits exactly the files its publications wrote (`project_charge_paths`), in the Git queue, after any chart or repair of the project ended |
| 6 | The charge pass ran on the automation lane, blocking it through a commit's hooks | The pass runs off the lane, one at a time |
| 7 | A waiting charge wrote a default event every 5 s | A charge keeps its own reason; conditions that never clear alone pause it |
| 8 | A crash after the commit recorded the layer without its commit | The commit carries an `Ikore-Charge` trailer and is found again; the record and the state change share one guarded transaction |
| 9 | After layer 2 the charge stayed live forever | Until cut 2 the charge ends after layer 2 |
| 10 | The model, the revision and the count were not pinned or revalidated | The CLI and model are pinned at start; a moved revision recounts from the code as it is now |
| 11–19 | A branch pause never cleared; a detached checkout; consent granted before the branch warning; silent skeleton failures and slug collisions; failures counted across a pause; ceiling 0 and finished charges; a racing start; string-matched "nothing left" | A branch pause clears when the checkout is back; a detached checkout is refused; the warning comes before the consent; skeleton failures pause the layer, slugs are unique; a resume resets the failure count; limits are validated; the start is atomic; "nothing left" is counted from the index |

The review also exposed a flaky branch read: `git` started as a process sometimes failed under
load, and the branch read as `HEAD`. The branch and the main branch are now read from the
repository's own files, with `git` as the fallback.

A transient Windows failure starting the `git` process ("ResumeThread returned suspend count 2")
showed up once in the end-to-end test and paused the charge. A layer's commit that fails for a
reason other than a hook now retries at the next pass and pauses only after three failures in a
row.

## Counterproofs

Each guard was removed in turn and its test run in the strict profile; the source was restored.

| Guard removed | Test | Result |
|---|---|---|
| The state guard of a transition and the re-check before the commit | `a_stop_that_lands_while_a_layer_runs_keeps_the_charge_stopped_and_commits_nothing` | fails (the stopped charge moved on) |
| Commit only the paths the layer wrote (the whole `observatory/` instead) | `a_layer_commits_only_what_the_charge_wrote` | fails (the developer's draft committed) |
| The ceiling only before a batch (before every step instead) | `the_ceiling_never_holds_steps_that_cost_no_tokens` | fails (layer 1 held) |
| The sample counts completed batches only | `a_sample_estimates_only_from_batches_that_completed` | fails |

## Full tier

`NEXTEST_TEST_THREADS=4 scripts/test-tier.ps1 -Tier full` on the final tree: fmt, crate
boundaries and Clippy clean; nextest 3,735 passed, 0 failed, 33 skipped, 1 flaky
(`terminals::tests::a_stale_snapshot_with_the_backend_available_launches_at_once_and_rescans_once`,
outside this cut, passes in the strict profile); doctests pass.
