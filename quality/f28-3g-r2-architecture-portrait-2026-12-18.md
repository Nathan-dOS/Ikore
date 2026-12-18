# Feature 28 sublayer 3G, cut 2: module summaries and the architecture portrait (2026-12-18)

Branch `feat/f28-camada-3-g2`, cut from the integration branch at `5435850` (after cut 1).
Criteria `I81`–`I83`. The BB1 benchmark (`I86`) needs real models and waits for the single
consumption request; its offline protocol comes with a later change.

## What the change does

- **Layer 3** (`builtin:sky-summary`, the Sky Charter in another role): the `Purpose` of each
  component Constellation that has Stars and an empty `Purpose`, written from its Stars only.
  The host gives the section base in the prompt (no query spent), judges each module, sends
  missing ones back through the return loop, and asks again for a module left out at most twice.
- **Facts** (`ArchitectureFactsV1`, zero tokens): parts from the workspace's manifests, Regions
  from Sky, import edges from the brownfield resolution counted by source file, cycles (Tarjan),
  entry points, manifest dependencies, the repository's documents, unresolved imports, and every
  part without a graph (only Rust, TypeScript and TSX have one) as "Dependencies not measured in
  this part." A graph still being resolved is marked partial.
- **Layer 4** (`builtin:architecture-portrait`, the Teodolito): the strongest model the project
  allows, pinned when the charge starts, marked "light model" when only a light one is allowed.
  It receives only the facts, the summaries and the documents (redacted, bounded). It answers
  with `ArchitecturePortraitV1`: the map in three levels and `ObservedDecisionV1` proposals, each
  citing one countable fact.
- **The host recounts** every cited fact. A wrong count, an unknown unit or a unit without a graph
  goes back to the Teodolito through the loop. The host writes the map into the `hub`
  (`Purpose`, `Map`), adds its own sentences for parts without a graph and for the light model,
  and commits it as layer 4. The proposals stay in the app.
- **Bands and order**: rule (no exception, at least 5 cases), near rule (at least 20 cases and
  90%), else a fact; all provisional until BB1. A partial graph keeps every pattern a fact. At
  most 15 proposals per charge in the queue (editable per project), by level, reach and
  evidence; the rest is "more". A declared decision quotes its document word for word; declared
  with exceptions is a divergence. A refused pattern returns only when its cases change by a
  quarter or its band changes; an accepted pattern is not proposed again; a newer portrait
  supersedes older pending proposals.
- **Review**: accept or adjust the portrait; each proposal takes only the answers of its band.
  Accepting writes a `decision` Constellation (`Context` with the evidence, `Decision`,
  `Consequences`) and a decision Star, commits exactly those files in the developer's name, and
  records `ArchitectureRuleV1`. The Observatory format gives a decision Star no Coordinate, so the
  evidence is named in the `Context` (decision F28-Q89, open for the developer). A commit hook
  that refuses the decision removes the written files and lets Sky read the Observatory again.
- **Charge pipelines**: `builtin:sky-summary` and `builtin:architecture-portrait` are the app's own pipelines that only a charge starts; the Pipelines screen still lists the three defaults (a protected expectation fixes that list).
- **Migration** `V108__architecture_portrait.sql`: new tables only.

## Tests

| Test | Proves |
|---|---|
| `architecture_graph::tests` (4) | Counts by source file, cycles, manifests, location, "not measured" never guessed, a target or another unit without a graph refuses the claim |
| `project_portrait::tests::the_facts_measure_rust_and_say_what_they_could_not` | A real Cargo workspace mapped and resolved: parts, edges, the Python folder not measured, documents, technologies |
| `...a_wrong_fact_goes_back_to_the_teodolito_and_the_portrait_lands_in_the_hub` | A wrong count and a fact on a part without a graph come back in the same round; the next round writes the hub; layer 4 commits only the hub; the README is unchanged; the divergence card |
| `...only_an_accepted_decision_reaches_the_rules_sky_and_the_forge` | Pending: no rule, no Sky decision, nothing in the Forge's M6; the answer must fit the band; accepting writes the decision, its own commit by the developer and the rule |
| `...bands_limit_order_and_a_refusal_that_waits_for_new_evidence` | Order by level and reach, the limit, "more", facts; a refusal stands until the evidence moves by a quarter; the limit is editable and validated |
| `...the_teodolito_gets_the_strongest_model_the_project_allows` | The project's list wins; only a light model marks the portrait |
| `...the_developer_adjusts_a_portrait_whose_hub_already_exists` | Rewriting an existing hub (two inspects) and its commit |
| `...a_stop_while_the_teodolito_works_publishes_nothing` | A stopped charge writes no hub and records no proposal |
| `...a_graph_still_being_resolved_proposes_no_rule` | Partial graph: the rule stays a fact |
| `...a_refusal_and_an_accept_never_both_land` | A refused proposal cannot be accepted afterwards; no rule, no file |
| `...a_refused_pattern_is_the_same_whatever_the_order_of_its_lists` | The refusal memory ignores list order; `gemini` is not read as `mini` |
| `project_charge::tests::the_layers_commit_only_observatory_and_a_reopened_app_goes_on_without_repeating` | The whole charge on a Python project: four layers, four commits, only `observatory/`, the tax module summarized and the shipping module left alone, the hub saying "not measured" |
| `f28_default_pipelines_e2e::the_charge_samples_waits_for_the_developer_then_commits_the_four_layers` (Windows) | The same through the lane with `cli_fixture` as the Sky Charter, the summarizer and the Teodolito |

## Clean-context review

A read-only reviewer read the diff before the PR. Every finding was fixed or decided.

| # | Finding | Fix |
|---|---|---|
| 1 (blocking) | The host's Sky grant allowed one query; rewriting an existing hub needs two inspects, so adjusting a portrait always failed | The host grant allows 8 queries; `the_developer_adjusts_a_portrait_whose_hub_already_exists` |
| 2 (blocking) | Layer 3 spent a query per module on `inspect` with a budget of 3, so a batch of 8 summarized 3 and marked the rest done | The section base is in the prompt; only summarized or skipped modules count as done; a module left out is asked at most twice |
| 3 | An interrupted summary or portrait execution was never resumed after a restart | The default tending covers both pipelines |
| 4 | A refusal racing an accept could leave a rule on a refused proposal; a hook refusal left a published decision readable by the M6 | Answers run one at a time in the project's Git queue; the accept re-reads the state there and records the rule only when it accepted; a refusal waits while decision files exist; a hook refusal withdraws the files and reindexes Sky; the decision's path is recorded before it is written |
| 5 | A stop during layer 3 or 4 still published | The charge's state is checked before publishing and in the recording transaction |
| 6 | Dishonest facts: a target without a graph made a free rule; a partial graph still proposed rules | Such claims are refused; a partial graph keeps patterns as facts; unresolved imports are counted in the facts |
| 7 | A file outside every Region counted in a unit the checker rejected | Those units are Regions too |
| 8 | `gemini` matched `mini`; the catalog read old snapshots | Name segments; the newest snapshot |
| 9 | After a resume, one failed step paused again | Steps have their own resume point |
| 10 | Reordered lists bypassed the refusal memory; accepted patterns came back | Canonical fingerprint; accepted patterns filtered |
| 11 | A crash during accept left an orphan file | The path is recorded first and reused |
| 12 | Smaller gaps | An unreadable Observatory pauses layer 3; "The code is right" says it records no rule; a newer portrait supersedes older pending proposals; the limit is per charge, not refilled (decision F28-Q90) |

## Counterproofs

Each guard was removed in turn and its test run in the strict profile; the source was restored.

| Guard removed | Test | Result |
|---|---|---|
| The recount of the cited fact | `a_wrong_fact_goes_back_to_the_teodolito_and_the_portrait_lands_in_the_hub` | fails |
| The refusal memory | `bands_limit_order_and_a_refusal_that_waits_for_new_evidence` | fails |
| The app's own "not measured" sentence in the map | `a_wrong_fact_goes_back_to_the_teodolito_and_the_portrait_lands_in_the_hub` | fails |
| A partial graph keeps patterns as facts | `a_graph_still_being_resolved_proposes_no_rule` | fails |
| A stopped charge publishes nothing (both checks) | `a_stop_while_the_teodolito_works_publishes_nothing` | fails |
| A refused proposal never becomes a rule | `a_refusal_and_an_accept_never_both_land` | passes with three of the four guards removed (state read before the queue, re-read inside it, the refusal's wait on written files, the rule only for the answer that accepted); fails with all four removed |

## Full tier

`NEXTEST_TEST_THREADS=4 scripts/test-tier.ps1 -Tier full` on the final tree: fmt, crate
boundaries and Clippy clean; nextest 3,752 passed, 0 failed, 33 skipped, 1 flaky outside this cut
(`f28_pipeline_calls_e2e::a_chain_of_pipelines_stops_at_max_hops`, passes in the strict profile);
doctests pass. A first run failed two expectations that fix the list of defaults on the Pipelines
screen, one of them protected: the charge's pipelines left that list.
