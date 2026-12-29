# Feature 28 Sublayer 4C: decisions, review, sounds and `ComponentTreeV1` (2026-12-22)

- **Branch**: `feat/f28-camada-4-c`, base `ac49bd5` (the Layer 4 integration with the closed Layer 3, PR #94).
- **Policy**: offline, isolated `IKORE_DATA_DIR`, no real model or provider, no edit to `third_party/gpui`, no SQLite migration, nothing merged into `main`.

## What it delivers

| Part | Behaviour |
|---|---|
| Needs you (`N163`, `I97`) | One list of what waits in every project, from the rows that hold each wait. The counter or `Ctrl+J` opens the card over any screen; digits, `Enter` and `Esc` answer it. What cannot be taken back asks first, with the keyboard on the button that changes nothing. |
| Review (`I41`, `I42`) | A page over the screen with the diff, who wrote each line, notes on a line or a range, and one batch for the agent. Closing it gives the screen back as it was, also when the review is of another project. |
| `ComponentTreeV1` (`I58`) | One native renderer for the eight components, from 400 px up. The facts of the host come at once; the page of the visualizer joins later, marked `agent-written`, without moving what is being read. |
| Sounds (`I36`) | Three synthetic sounds with a volume and a switch each. Things that happen together make one sound, a reminder makes none, and nothing plays while a note is being dictated. |
| `F28-Q66` | What happened after the last look is read from a stored cursor, so a restart announces nothing twice. |

The Companion no longer opens by itself (`N242`).

## What the review found

A clean-context, read-only review of the diff returned 20 findings. All were confirmed in the code and fixed, with a test for those that lost data or answered by mistake:

| Severity | Defect | Now |
|---|---|---|
| High | Text being written was lost by `Ctrl+J`, `Esc`, a click on another entry or an answer given elsewhere. | It is kept by entry and comes back where it was. Approving over it asks first. |
| High | A checkpoint of the feature creation could be approved from the card, without the page that shows it. | The card only opens it in the Forge. |
| High | Holding `Enter` could answer the next entry too. | A repeated key answers nothing. |
| High | A project that could not be read lost its entries and the count dropped. | It keeps what it had, and the card names it. |
| Medium | Shortcuts of the screen under the card or the page still acted on it. | They are off while something covers it. |
| Medium | Notes were written on the interface thread. | They go to the host in order, off it, and a batch waits for them. |

Driving the release build by mouse and keyboard found five more, all fixed: a long receipt squeezed the count out of the title of the card; a line count had no thousands separator; the demonstration played no sound; a notice came up over the card, and now waits for it to close; and, from 4A, `Ctrl+J` with nothing waiting ran the next step of the project, which in a new one opens the dialog of a new feature.

## Evidence

- **Full tier** (`scripts/test-tier.ps1 -Tier full`, `NEXTEST_TEST_THREADS=4`, `target/test-tier/20261223-005130-full.json`): 4,105 passed, 0 failed, 34 skipped at `1942846`. The five flaky tests passed under `--profile strict`. After that commit only the interface changed (`Ctrl+J` with nothing waiting, notices under the card, and the sounds of the demonstration): its 765 tests passed, and the CI of the pull request ran everything again. Formatting, crate boundaries, Clippy with `-D warnings` and doctests passed.
- **New suites**: `needs_you_tests` and `activity_events_tests` on a real database, `needs_you::tests` and `checkpoint_review::tests` by keyboard and pointer, `needs_you_core_tests` on a real core with no provider, and `component_tree_tests` at 400 px and at the width of a page.
- **Protected backend tests**: the eight files stay as they were.
- **Visual QA**: 112 captures: 14 scenarios, dark and light, normal and reduced motion, 1440x900 and 1280x800, from the release binary, in `target/visual-qa/4C/final/`. The release build was also driven by mouse and keyboard on the demonstration and on a real folder with isolated data.

## Latency (`ADR-039`)

Release binary at `1942846`, `1440x900`, 120 Hz display, 160 measured frames after 40 of warm-up, two runs each, no build or test running; the table has the worst value of the two. Milliseconds.

| Scenario | P50 | P95 | P99 | Maximum |
|---|---|---|---|---|
| `idle` | 8.34 | 9.01 | 10.48 | 10.48 |
| `shell-single-page` | 8.37 | 10.31 | 11.88 | 13.11 |
| `pipelines-v4-scale` (15 pipelines, 120 blocks) | 8.37 | 11.37 | 13.55 | 15.09 |
| `review-large-diff` (4,000 changed lines, 60 files beside it, scrolled on every frame) | 9.23 | 12.63 | 14.43 | 16.85 |

The first measurement failed twice over. The P99 was 18.06 ms, because the 120 blocks of the canvas were painted under a page that hides them. And `fixtureReady` was false: the real core knew nothing of the invented checkpoint and replaced the large file with an error page, so the number was not even of the right screen. The screen under a page is now laid out and not painted, which keeps what its elements remember, and the scenario puts the core aside. 1 of 320 frames took longer than 16.67 ms.

The fixed P95 limit of 8.33 ms still fails on this display with the app at rest (`F28-C4-4A-1`). The limit was not changed.

## Reading a capture

`PrintWindow` may read a frame the GPU is still drawing: the canvas and the text over buttons are missing. The screen itself was right: 60 of 60 readings of the desktop were identical while 4 of 5 captures were cut. It happens some seconds after the start, while something on the screen moves. `capture-ui-visual.ps1` captures before that, and all 112 images were whole; a longer session by hand should take each image a few times and look at it. The size of the file does not tell a whole frame from a cut one: under a dialog that darkens the screen the cut one is larger.

## Changes to existing tests

- `companion_dock`: `pending_decisions_are_badges_on_restore_and_autoopen_only_once_later` asserted that the Companion opens by itself. `a_new_decision_is_a_badge_and_never_opens_the_companion` replaces it.
- `layout_tests.rs`: one line, the new field `authors` in a fixture.
- `checkpoints_tests.rs`: the text of a long wait has its plurals right.

## Not in this sublayer

- A run that waits for quota cannot move to the backup model from the card: the core has no such command.
- Approvals of the star repair are not in the list.
- The analysis and the plan open the Forge as it is; their pages are 4D5b.
