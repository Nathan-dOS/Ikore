# Feature 28 sublayer 3G, cut 3: the architecture rule engine (2026-12-18)

Branch `feat/f28-camada-3-g3`, cut from the integration branch at `cc0df76` (after cut 2).
Criteria `I84` and `I85`.

## What the change does

- **The engine** (`pipeline_files/rules.rs`) counts every accepted rule the app checks
  (dependency direction and prohibition, cycles, location, manifest dependencies) again, without
  tokens. It runs from the lane, between pulsations, at every new revision of the checkout whose
  import graph is complete (the freshness key includes the brownfield map's state), and at least
  daily for exceptions that expire. It never counts during a pulsation or on a graph still being
  read.
- **Who broke it**: the close of a pulsation records what its delivery broke. Afterwards the
  engine opens no card for a rule and a subject the close reported since the last count; any
  other new violation was made by hand and becomes a card ("fix the code, accept the exception,
  change the rule"), one open card per subject. A violation fixed in the code closes its card;
  "fix the code" that is not followed by a fix brings the card back at the next count.
- **Exceptions with a date or a condition** (`RuleExceptionV1.expiresAt`, `condition`): a date
  ends at the end of that day in the developer's time zone. An expired exception opens one card
  (renew, remove or fix) and never a second card for the same path.
- **"Update the portrait"**: a new part, a new Region of at least 10 files (provisional) or a new
  arrow between parts since the latest portrait of the whole project. One card per set of changes;
  a newer set replaces the open one; a dismissed set is not offered again.
- **"Portrait this part"**: offered once per part, only when every public symbol of the part has a
  verified Star and no charge is live; one symbol short is not 100%. Both cards run the Teodolito
  outside a charge with the scope in its prompt (the part, or the changes, and the current map).
  A portrait of one part does not supersede the project's other pending proposals. The lane commits
  the hub it wrote, once, with exactly its files; a commit that keeps failing stops after three
  attempts.
- **The close** (`FitDeclarationV1`, recorded per pulsation with `record_task_fit`; the Forge fills
  it in 3F cut 4): the Integrator's deterministic prechecks receive, as host evidence, the
  violations new since the last count that reach the files the delivery changed (a manifest counts
  for its package). Within the exceptions an approved break grants, rule by rule, nothing is
  found (and the engine will not open a card for it); beyond them, "goes beyond the exceptions";
  modules and arrows the task did not declare are findings too. Nothing blocks. A rule that cannot
  be counted, or no Sky index, is an evidence gap, never a pass. The count runs off the async
  runtime.
- **Migration** `V109__architecture_rule_engine.sql`: new tables only.

## Tests

| Test | Proves |
|---|---|
| `a_change_by_hand_that_breaks_a_rule_becomes_one_card_never_silence` | A commit by hand that breaks a rule opens one card; the same revision is not counted twice; a later commit does not repeat it; accepting the exception closes it and records the exception with its condition |
| `a_violation_fixed_in_the_code_closes_its_card` | Fixed in the code, the card closes as fixed; the new arrow offered "Update the portrait" |
| `an_exception_that_expires_gets_one_card` | Before and after the date (pure count); through the engine, one expiry card, never repeated, and no second card for the path |
| `at_the_close_a_delivery_inside_the_exception_finds_nothing_and_one_beyond_finds_it` | Within the approved break: no finding; beyond it and outside the declared modules: findings; afterwards no card for what the pulsation did |
| `a_rule_that_cannot_be_counted_is_a_gap_at_the_close` | A rule whose target lost its graph comes back as a gap |
| `a_new_part_offers_to_update_the_portrait_once` | A new crate offers the update once; dismissed stays dismissed |
| `a_part_at_99_percent_is_not_offered_and_at_100_percent_once` | One symbol short: no offer; every symbol charted: one card, once |
| `portraying_a_part_runs_the_teodolito_outside_a_charge_and_commits_the_hub` | The card starts the Teodolito with the part's scope and the current map; the lane commits the hub once |
| `f28_architecture_close_e2e::the_integrator_receives_the_rule_the_delivery_broke` | A composed pulsation reaches its Integrator and the reviewer's prompt holds the architecture finding; the stage still reaches its human review |

## Clean-context review

A read-only reviewer read the diff before the PR. Every finding was fixed or decided.

| # | Finding | Fix |
|---|---|---|
| 1 (blocking) | A rule that could not be counted passed silently at the close | Uncounted rules and a missing index are evidence gaps; `a_rule_that_cannot_be_counted_is_a_gap_at_the_close` |
| 2 (blocking) | Files of an approved break became "by hand" cards after the merge; break exceptions were not tied to a rule | Break exceptions are per rule (`BreakExceptionV1`); a file within one is recorded as `within_exception`, so the engine opens no card |
| 3 | The attribution key differed between close and engine for unit rules; a report silenced a path forever; old violations were blamed on the delivery; manifests were missed | Both use the engine's subject (file or unit); the engine only skips close findings since its last count; the close reports only violations new since the last count; a manifest counts for its package |
| 4 | The engine counted stale or half-built graphs and recorded them as checked | It skips a partial graph or a running map; the freshness key includes the brownfield map's state |
| 5 | An expired exception opened two cards | Expired paths stay out of the manual cards |
| 6 | The engine raced card answers | Rules and the last head are read in the engine's own transaction |
| 7 | Portrait commits retried forever; one project's error stopped the pass | Three attempts at most; errors are logged per project |
| 8 | "Portrait this part" superseded the whole project's proposals, became the structure's reference, and could race a charge | A part's portrait supersedes nothing; the structure compares with full portraits only; refused during a charge |
| 9 | Card answers left stale state | "Change the rule" closes the rule's other cards and drops its count; edits on a retired rule are refused; "fix the code" brings the card back if not fixed |
| 10 | "Update the portrait" not once per change set | One card per set (its digest); a newer set replaces the open one |
| 11 | The fit contract was not usable by 3F | Modules carry their scope, touched rules and break exceptions are separate, per rule; recorded per pulsation at dispatch (decision F28-Q94). The card API is the contract the screens of 4C and 4D5 use |
| 12 | The Integrator hook ran synchronously; dates ended at UTC | The count runs on a blocking thread; a date ends at the end of the developer's day |

## Counterproofs

Each guard was removed in turn and its test run in the strict profile; the source was restored.

| Guard removed | Test | Result |
|---|---|---|
| The engine skips what the close reported | `at_the_close_a_delivery_inside_the_exception_finds_nothing_and_one_beyond_finds_it` | fails |
| A file within an approved break is recorded | `at_the_close_a_delivery_inside_the_exception_finds_nothing_and_one_beyond_finds_it` | fails |
| An expired exception is not also a change by hand | `an_exception_that_expires_gets_one_card` | fails |
| A rule that cannot be counted is a gap | `a_rule_that_cannot_be_counted_is_a_gap_at_the_close` | fails |
| A part is offered at exactly 100% (one short allowed instead) | `a_part_at_99_percent_is_not_offered_and_at_100_percent_once` | fails |

## The decisive proof of 3G

`project_charge::tests::decisive_proof_interrupted_after_the_sample_and_between_layers_goes_on_without_repeating`
plays the whole charge on a temporary repository. It is interrupted twice; each time the app closes
and the developer changes and commits a file, then the charge resumes:

- after the sample, a new public symbol: the count is revalidated (5 symbols) and the new symbol
  is charted;
- between layers 2 and 3, a charted function changes: its Star goes stale for the repair, and the
  charge does not chart it again.

At the end: five chart executions (one per symbol, none repeated), one summary, one portrait; four
layer commits beside the developer's two, each with only `observatory/` files; nothing outside
`observatory/` left changed; each Star charted once. The engine with and without a valid
exception is the rule engine's tests above (an accepted exception keeps it quiet, an expired one
opens its card).

## Full tier

`NEXTEST_TEST_THREADS=4 scripts/test-tier.ps1 -Tier full` on the final tree: fmt, crate
boundaries and Clippy clean; nextest 3,762 passed, 0 failed, 33 skipped, no flaky test; doctests
pass.
