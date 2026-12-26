# Feature 28 Sublayer 4F: live icons and quota rings (2026-12-26)

- **Branches**: `feat/f28-camada-4-f1` to `-f5`, base `674a936` (the Layer 4 integration with the finishing pass 2, PR #116).
- **Policy**: offline, isolated `IKORE_DATA_DIR`, no real model or provider, no edit to `third_party/gpui`, nothing merged into `main`. One departure, in the `idle` measures: see "What the measures did".
- **Migration**: `V117__quota_usage_requests.sql`, one new table (`quota_request_snapshots`) and one view (`quota_history`); no existing table changes shape.

## What it delivers

| Part | Behaviour |
|---|---|
| Live icons | 26 icons drawn as separate pieces, each piece on its own track. The whole button plays its icon on hover, on keyboard focus and on a click. The still drawing is the one the app had. |
| Quota of Claude | Asked of the user's own Claude Code (`get_usage`), at most every five minutes. The limits of a model are read apart and hold nothing back. |
| Quota rings | One ring per metered CLI at the top left, in the colours of its provider, showing what is **left**. Below 30% the number shows in amber; at zero, a clock. |
| Card | Opens on hover after 150 ms, closes 200 ms after the pointer leaves, stays on a click, and works from the keyboard. |
| Other places | Settings, the page of an agent, Resources, Home and Companion say "left", and never the number of another account. |

The old pill and 464 baked frames (29 folders) left the app.

## What the review and the use found

**In the finishing pass 2**, whose diff was read again before building on it: the reader of a ZIP
counted folders as files. It was older than that pass; fixed here with a test.

**In 4F:**

A clean-context, read-only review returned nine findings; eight were fixed. The ninth is kept and
recorded: a Claude run that starts two to five minutes after a reading gets no attributed use,
because the plan is read at most every five minutes (it already was so for Codex).

Using a real build and looking at each capture found five more, all fixed: the card closed with the
pointer on it, and also when the pointer jumped from the ring to it in one move; a dotted halo
around the ring of Antigravity; the pencil of Notes out of place; and two different numbers for
Antigravity on two screens. Continuous integration found that the fixture CLI mistook a Companion
launch for `get_usage`, and one wrong expectation in a test of this delivery.

## What the measures did

The `idle` scenario of `benchmark-ui-latency.ps1` opens the real app, and an active window reads the
plan of the CLIs installed on the machine. That was so before 4F, for Codex and Antigravity; with
4F it also starts Claude Code for `get_usage`. The six `idle` rounds of this delivery most likely
did it on the developer's machine. It asks for numbers of the plan and no model, and the data
folder of each round is deleted at the end, so there is no record to confirm it. The other
scenarios, the captures and the demonstration put the core aside before anything is read.

An app opened to be measured now reads no account (`an_app_that_is_measured_reads_no_account`).
Two more `idle` rounds, with the process tree of the app read about three times a second, saw no
process but the console of the debug build.

## Evidence

- **Full tier** (`scripts/test-tier.ps1 -Tier full`, `NEXTEST_TEST_THREADS=4`): on `44cf7ff`, 4,647
  tests: 4,647 passed, 34 skipped, 7 doctests passed. Two tests outside this delivery passed on the
  second try (`cli_executor` and `f28_pipeline_calls_e2e`, waits that ran out on a busy machine);
  both are green with `--profile strict`.
- **Focused**: `live_icon`, `rail_tests`, `quota_ring::tests`, `quota::meter_tests`, `plan_usage`,
  `f28_quota_request_upgrade` (upgrade from V116 beside a history that keeps its shape) and
  `f28_quota_usage_request_e2e` (the fixture CLI, never the real one).
- **Gates**: formatting, crate boundaries and Clippy with `-D warnings`.
- **Protected backend tests**: the eight files stay as they were.
- **Changed tests**: the two tests of the old pill in `layout_tests.rs` gave way to
  `quota_ring::tests` and `the_page_of_an_agent_shows_the_quota_of_its_cli`;
  `cli_validation_gate.rs` expects "has 5% left" where it read "is 95% used".
- **Visual QA**: `target/visual-qa/4F/`, release build: 60 captures at 1440x900 in the four
  quadrants and 16 at 1280x800 and 960x640, compared with `Prototipo-v4-Icones-e-Cota.html`.
- **By hand**: the release build used with pointer and keyboard on `demo-4f`: the way from a ring to
  its card and to another ring, Refresh until the limit, `Tab`, `Enter` and Connections.

## Latency (`ADR-039`, `F28-C4-4A-1`)

Release build, 1440x900, 120 Hz, nothing else building or testing
(`scripts/benchmark-ui-latency.ps1 -IdleReport`; every report says `passed`; limits: P99 16.67 ms, P95 idle + 4 ms).

| Scenario | Samples | P95 | Idle P95 | P99 |
|---|---|---|---|---|
| `rail-live`, round 1 | 600 | 10.04 ms | 9.44 ms | 10.55 ms |
| `rail-live`, round 2 | 600 | 9.95 ms | 9.14 ms | 10.64 ms |
| `home-scale`, round 1 | 600 | 9.82 ms | 9.44 ms | 10.38 ms |
| `home-scale`, round 2 | 600 | 9.92 ms | 9.14 ms | 10.57 ms |

In `rail-live` the pointer of the measured window walks over the whole rail and the rings, by
messages to that window alone.

**At rest.** Icons and rings asked for no frame in 1,200 frames of the `idle` scenario
(`-WarmupSamples 240`), in every round; the same count gave 1,800 and 114 with the pointer on the
rail. The count comes from debug builds, since it began to skip the warm-up after the release build:
a state of the status bar plays once, for half a second, while the app opens. With three rings on
the screen, `rings_at_rest_and_with_reduced_motion_ask_for_no_frame` says the same.

## Not verified here

- **The real quota**: no real account was read. Comparing each ring with what its CLI shows is
  Nathan's part of the final approval.
- **OpenCode and Gemini CLI**: they have a face, and no source reads their plan yet.
