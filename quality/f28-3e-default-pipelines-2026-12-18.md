# Feature 28 3E: default pipelines outside the pulsation (2026-12-18)

Sublayer 3E of Feature 28 restores the app's default pipelines outside the pulsation and
retires three Feature 27 templates (`I55`, `I56`, `I57`, `I61`). Branch
`feat/f28-camada-3-e`, cut from the Layer 3 integration branch at `476c754`.

## What changed

- `pipeline_files/defaults.rs`: the three defaults (`builtin:star-repair`, `builtin:sky-chart`,
  `builtin:notes`) as `PipelineFileV1` values shipped with the app, on in every project until the
  developer turns the repair or the chart off (`pipeline_default_overrides`). Each has a host
  starter; the graph engine runs the rest.
- `pipeline_files/star_repair.rs`: Sky's `stars.stale` envelopes are queued per project and
  branch in the Sky writer's own transaction (`star_repair_items`), one round at a time, at most
  `star_repair.max_stars_per_round` Stars (8, provisional). After each answer the host judges each
  Star; an unsettled one goes back alone through the return loop and is quarantined after three
  tries, with a `stars.quarantined` Sky event. Only agent-written descriptive Stars updated in
  place publish alone; a person's Star, a decision, a deletion or a conflict of meaning waits for
  approval (`star_repair_approvals`), which runs the proposal through Sky again.
- `pipeline_files/sky_chart.rs`: zero-token precheck (consent, index, public symbols without a
  verified Star), up to K symbols (12, provisional) from the pulsation's Regions then those one
  Line away (all Regions on request from the Observatory), the selection and why that many
  recorded (`sky_chart_selections`), consent read again between rounds and before publishing.
- Notes: the Notes runtime is the agent of `builtin:notes`; each Scribe turn is recorded as one
  silent execution, and `NoteReady` starts listening repository pipelines once per note.
- Feature 27: only `builtin:feature-handoff` is seeded; the retired templates keep their rows and
  history and say what replaced them.
- Migration `V106__default_pipelines.sql`: new tables only.

## Feature 28 Q44 register (frozen expectations changed at the template swap)

The six expectations below assumed the four Feature 27 templates. Each failure was reproduced
after the swap and before editing (strict profile, `6 tests run: 0 passed, 6 failed`), and the
new proofs of migration, history and single trigger were written first
(`f28_default_pipelines_upgrade`, `pipeline_defaults::tests`, `notes_pipeline_tests`).

| Test (`custom_pipelines/tests.rs`) | Original failure | Obsolete expectation | New expectation |
|---|---|---|---|
| `builtin_default_pipelines_seed_idempotently_and_keep_user_global_quota` | `left: 1, right: 4` at line 1570 | four built-in globals, four template rows | exactly `["builtin-feature-handoff"]`, one template row, and the three defaults listed |
| `builtin_templates_are_immutable_but_support_activate_trigger_override_archive_and_children` | `NotFound("pipeline")` activating `builtin-companion-notes` | the notes template is activatable | the same immutability, override, archive and child checks on `builtin-feature-handoff` |
| `canonical_pipeline_step_builds_hardened_context_and_refuses_custom_cli_backend` | `NotFound("pipeline")` activating `builtin-companion-notes` | a template runs the Notes Scribe | a project pipeline with the same canonical Notes Scribe step, same assertions |
| `domain_trigger_outbox_fires_on_all_four_events_and_dispatches_idempotently` | `NotFound("pipeline")` activating `builtin-companion-notes` | templates listen to the note and the Integrator checkpoint | project pipelines listen to them; four events, four runs, idempotent, same labels |
| `deleting_a_project_purges_domain_trigger_outbox_and_keeps_builtins` | `left: 1, right: 4` at line 1996 | four template rows remain | one template row remains |
| `a_global_pipeline_serves_each_project_that_adds_it_and_is_adopted_when_it_opens` | `left: 1, right: 4` at line 792 | four built-in globals offered | exactly `["builtin-feature-handoff"]` offered |

The last test is not among the names the prompt listed as hints; its expectation is the same
count of templates, incompatible with the swap in the same way. The other protected suites are
unchanged (blob hashes equal to the Layer 3 base).

## Tests

Focused: `cargo nt --profile strict --no-fail-fast -E 'test(pipeline_defaults::) | test(star_repair::) | test(sky_chart::) | test(notes_pipeline_tests::) | binary(f28_default_pipelines_e2e) | binary(f28_default_pipelines_upgrade)'`.

## Clean-context review

A read-only reviewer read the whole diff before the PR. Every finding with an effect was fixed.

| # | Finding | Fix |
|---|---|---|
| 1 (blocking) | An interrupted or paused repair or chart blocked its queue forever (no screen of this layer resumes a default); a model the project does not allow left the execution waiting for a choice nobody makes | Every 5 s the lane resumes an interrupted default and sends a paused one back to its queue as a failed round (a try spent); one repair round per project; the model gate is checked before starting (`F28-Q83`) |
| 2 | A failure of the repair queue rolled back the Sky writer's whole batch | The queue runs in a savepoint and only logs its failure |
| 3 | A `NoteReady` listener that could not start undid the structured note | Same savepoint; the note always commits |
| 4 | `stars.quarantined` events were lost (one row per generation, `INSERT OR IGNORE`), and the failure path emitted none | Quarantines merge into the generation's row; the last failed try quarantines with the event |
| 5 | A round could repair and publish against another branch's checkout | Rounds start and publish only with the checkout on the queued branch; otherwise the Stars go back without a try spent. The chart uses only the checkout branch's generation; an approval waits for the right checkout |
| 6 | A stopped chart could still publish; a resumed one could publish twice; two keys for one symbol published two Stars | Settle checks the execution still runs; the selection records `published_at`; one Star per symbol and only the Constellations those Stars use |
| 7 | Approvals: no branch filter, a conflict "approved" marked the Star published, a double answer could run twice | Branch filter; a conflict taken over is `Acknowledged` and the Star dropped; the proposal is taken in one transaction (`deciding`) |
| 8 | No pulsation check at publication, nor in the chart | Both check it at start and before publishing |
| 9 | A stop started the next round at once; one failing project stalled every kick | Rounds start from the lane pass, one project at a time with its own error |
| 10 | `skipped` lines burned rounds; matching by last name could confuse two symbols | `skipped` lines settle a symbol (recorded as a miss with the reason); the last name matches only when unique in the file |
| 11 | A crash between the pulsation event's dispatch and the chart's start loses that chart | Accepted and recorded in `F28-Q83`: the next pulsation or an Observatory request covers the Region |

## Counterproofs

Each guard was removed in turn and the test that proves it was run in the strict profile; the
source was restored afterwards.

| Guard removed | Test | Result |
|---|---|---|
| A person's Star counts as written by an agent | `a_mixed_batch_publishes_the_agent_stars_and_parks_the_rest_without_holding_them` | fails (`star_...R1B` published) |
| Consent always granted | `without_consent_or_an_index_or_after_revoking_it_the_chart_ends_before_any_model_call` | fails |
| An interrupted default is not resumed | `an_interrupted_round_resumes_and_one_paused_for_the_developer_goes_back_to_the_queue` | fails |
| One round per project, in both the database check and the lane's pre-check | `stale_events_during_a_round_wait_for_the_next_and_an_old_generation_changes_nothing` | fails (a second round in parallel) |
| `NoteReady` sent on a refinement with a key per send, instead of once per note | `a_note_calls_the_scribe_once_and_sends_note_ready_once_to_a_listener` | fails (`left: 2`) |

The first attempt at the last two removed one guard each and the tests still passed: each is
held twice (the lane checks for an active round before reading the branch, and the note's key
makes a second `NoteReady` a duplicate). Removing both guards makes each test fail.

## Full tier

`NEXTEST_TEST_THREADS=4 scripts/test-tier.ps1 -Tier full` on the final tree: fmt, crate
boundaries and Clippy clean; nextest 3,714 passed, 0 failed, 33 skipped, 1 flaky
(`sky_host::human_edit_watcher::tests::prepare_sky_agent_session_reconciles_active_incident_and_queues_persistent_banner`,
a known Sky timing test); doctests pass. The flaky test and the one flaky test of the run before
the review fixes (`terminals::tests::a_stale_snapshot_with_the_backend_available_launches_at_once_and_rescans_once`)
both pass in the strict profile.
