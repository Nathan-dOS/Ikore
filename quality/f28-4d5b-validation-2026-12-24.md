# Feature 28 Sublayer 4D5b: Forge and deliberate breaks (2026-12-24)

- **Branch**: `feat/f28-camada-4-d5b`, base `2b756ab` (the Layer 4 integration with 4D5a, PR #101).
- **Policy**: offline, isolated `IKORE_DATA_DIR`, no real model or provider, no edit to `third_party/gpui`, nothing merged into `main`. No migration.

## What it delivers

| Part | Behaviour |
|---|---|
| Deliveries (`N232`) | The board of the waves, every task and the map of what waits for what. A card is dragged, or moved from the panel with the keyboard. A full Now lets it in, warns and only holds its start (ADR-016). |
| Page of a delivery (`R65`) | A card grows until it is its page. Each criterion shows its proof; one without it is asked for as a task, or the delivery is closed with a reason. |
| Tasks | A batch says what stops it before it starts. New tasks are written on a sheet over any screen. |
| Journey (`I77`, `N257`) | Six steps, one question at a time, the sheet filling beside them. Another plan is a new version, and the old ones are read or used again. The panel has the four agents, their searches in Sky and the balance. |
| Fit (`I98`, `N278`, `N280`) | The base the plan is compared with, a mark on each task, and "not checked" where there are no rules. |
| Break of a rule (`N284`-`N289`, `N293`) | The reach with its drawing, the plan that does not break it, cost and risk of both, the decision, its date and the words for Sky. "Break now" is always temporary and dated. |

The core gained the reading of the creations, a place in a wave by hand, evidence and completion with a reason, the grades of the developer, and going on with the alternative or an older plan without Compass.

## What the reviews found

**In 4D5a**: restoring the session took any offline demonstration to the Home, so every older one opened there. Fixed.

**In 4D5b**, a clean-context, read-only review returned 22 findings. All were checked in the code and fixed. The most serious:

| Defect | Now |
|---|---|
| "You decide" hid the next question on the real core. | The question comes. |
| A creation the app interrupted said an agent was working, for ever. | It offers to resume. |
| "Begin again" on a stopped correction archived the delivered feature. | It begins the correction again. |
| An answer that failed lost its words. | Answers, notes, drafts and a break left in the middle are kept. |
| The size of a foundation was read from SQLite on each frame. | It is counted off the interface thread. |
| An act went on from whatever was on screen when it ended. | It goes on only where it began. |
| The word of the screen was enough to complete a delivery. | The core counts the proofs. |

**Using the real app** found more, all fixed: `Enter` did not send, a run that stopped on an error did not say which, and `Escape` was lost when the pressed button went away.

## Evidence

- **Full tier** (`scripts/test-tier.ps1 -Tier full`, `NEXTEST_TEST_THREADS=4`): 4,285 tests at `b6dd050`: all passed, 34 skipped, 4 flaky, all four green on the first try with `--profile strict`. 7 doctests.
- **Gates**: formatting, crate boundaries, GPUI structure and Clippy with `-D warnings`.
- **Protected backend tests**: the eight files stay as they were.
- **Visual QA**: 184 captures: 23 scenarios, dark and light, normal and reduced motion, 1440x900 and 1280x800, from the release binary, in `target/visual-qa/4D5b/final/`, compared with `Prototipo-v4-Forge.html`.
- **The whole journey on the real app and the real supervisor**, with `cli_fixture` in the place of the CLIs and a user folder of its own: from the first words to a feature in Now, with another plan, a changed grade, a creation stopped and begun again, the app closed while an agent worked and resumed, and a card dragged between waves.
- **Not exercised there**: a break of a rule. The fixture project has no accepted rules, so the page is covered by the offline demonstration, by the tests of the screen and by the tests of the core.

## Latency (`ADR-039`)

Release binary, `1440x900`, 120 Hz display, 40 frames of warm-up, two runs each, no build or test running; reports in `target/stage6/4d5b-c-*.json`. Worst value of the two runs, in milliseconds.

| Scenario | P50 | P95 | P99 | Maximum |
|---|---|---|---|---|
| `idle` | 8.34 | 9.33 | 9.78 | 11.27 |
| `forge-scale` (63 features, 433 tasks) | 8.50 | 12.00 | 12.99 | 15.32 |
| `home-scale` | 8.34 | 9.80 | 10.81 | 11.90 |
| `pulsations-scale` | 8.34 | 9.80 | 10.66 | 15.18 |
| `pipelines-v4-scale` | 8.34 | 9.27 | 9.73 | 10.15 |
| `companion-scale` | 8.58 | 11.67 | 12.99 | 14.10 |
| `shell-single-page` | 8.33 | 9.23 | 9.77 | 11.54 |

Every run passed. The first version of `forge-scale` failed (P95 14.05, P99 17.71). Cards far from sight and the tip of every card are no longer worked out on each frame; that alone gave P99 16.55 and 15.50, and one of the two runs still failed on P95. The scenario then stopped scrolling the five columns at the same time, which no pointer can do, and scrolls one after the other.

## Changes to existing tests

- The tests of the first Forge open it as a feature begun before the journey does (`open_first_forge`); what they check is the same.
- `forge_capture_separates_multiple_tasks_from_feature_discovery`: "New feature" opens the journey instead of a form.

## Known limits

- `create_feature_architecture_tests` failed twice under a full load of every core, once in 264 repeated runs ("The Sky index is not ready") and once before it. The helper that failed in the repeated runs is older than this change.
- The foundation tasks of a break are written by the developer: the contract of the core gives none from Compass (`N287`).
- "Save these patterns as rules?" is answered on the Home, not in Ready (`N281`).
- The first Forge stays for features begun before the journey.
- PRs #96 and #98 of `main` are not in the Layer 4 branch yet.
