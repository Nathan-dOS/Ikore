# Feature 28 Layer 4 finishing pass 1: Companion, Settings and Logs (2026-12-24)

- **Branch**: `feat/f28-camada-4-acabamento-1`, base `4cc0b6d` (the Layer 4 integration with 4D3, PR #103). Code in `f9a04f0`, and the reading of the week of the Logs in the commit that follows the evidence.
- **Policy**: offline, isolated `IKORE_DATA_DIR`, no real model or provider, no edit to `third_party/gpui`, nothing merged into `main`. No migration and no change in the core.

## What changed

No new function. Each capture was set beside the v4 prototype and brought closer to it.

| Screen | Before | Now |
|---|---|---|
| Logs | Blocks touched the edge and ran under the minimap; the chosen one had no mark in the list. | They keep their margins, and the chosen one has a ring. |
| Logs | A command or a wait still open counted as nothing on the tape and in "Where the time went". | It counts up to now, and the panel says it is still running or waiting. |
| Logs | The head and the bar of a run took four lines at every size, and "Blocks / Terminal" fell alone at 1280. | Three when the panel is closed, with the last 15 runs of the agent beside the replay. With it open at 1440 the runs keep a line of their own. |
| Logs | While the week was read the histogram started in 1969, and the screen and its panel counted nothing. | Its days are already there, and nothing is counted before it is read. The name of a day that does not fit is left out. |
| Settings | Rows, titles, choices and tables of many shapes over 21 pages, with groups named twice. | One shape for each, at a scale of its own, and the open page always in view in the list. |
| Companion | Code and strong words read as plain text; copy and branch covered the reply. | They have letters of their own, and the actions wait at the end of the line of the model. |
| Keyboard | After a click the keys of Pulsations were dead, and Space acted twice in the Logs. | The keys of the screen answer, once. A control reached with Tab keeps Space. |
| Keyboard, every screen | When what had the keyboard left the screen, no shortcut answered. | The shell takes it back. |

Two causes are worth keeping: `gpui::list` ignores horizontal padding, and a shadow without blur
paints nothing, so rings are drawn as borders (`widgets::ring`).

## What the review found

A clean-context, read-only review of the diff returned 11 findings. All were checked in the code
and 9 were fixed: the marks of a reply were lost when its width changed; a strong word made part of
a heading thinner; the replay lost its block when the filter changed; an open wait was said to have
ended; the sum of the steps was quadratic; and four smaller ones. Two were left as they are: the
same words with and without a mark in one message are both drawn with it, and one small allocation.

## Evidence

- **Full tier** (`scripts/test-tier.ps1 -Tier full`, `NEXTEST_TEST_THREADS=4`): 4,335 tests, all passed, 34 skipped, 3 flaky (two of the CLI executor and one of the default pipelines), all three green with `--profile strict`. It ran on `f9a04f0`; after the reading of the week was changed, the 939 tests of the interface ran again and passed, and the CI of the pull request runs them all.
- **Gates**: formatting, crate boundaries, GPUI structure and Clippy with `-D warnings`.
- **Existing tests that changed**: the size of the Settings window, half a pixel of rounding in the alignment of its controls, and the place of copy in a reply.
- **By hand**: mouse and keyboard on the real window, on the demonstration and on a real folder with the real core and no CLI in `PATH`.
- **Visual QA**: 288 captures: 36 states, dark and light, normal and reduced motion, 1440x900 and 1280x800, from the release binary, in `target/visual-qa/acabamento-1/final/`, set beside the v4 prototypes; 8 more of the Logs while they are read, from the development binary; and every page of Settings on the demonstration and on a real folder.

## Latency (`ADR-039`)

Release binary, `1440x900`, 120 Hz display, no build or test running; reports in
`target/stage6/acabamento-1/*.json`. In milliseconds.

| Scenario | Samples | P50 | P95 | P99 | Maximum |
|---|---|---|---|---|---|
| `idle` | 380 | 8.32 | 9.26 | 10.27 | 11.61 |
| `logs-scale`, run 1 | 380 | 8.37 | 10.03 | 11.98 | 24.54 |
| `logs-scale`, run 2 | 380 | 8.34 | 9.40 | 11.13 | 19.26 |
| `companion-scale`, run 1 | 120 | 8.31 | 9.13 | 10.27 | 10.50 |
| `companion-scale`, run 2 | 120 | 8.32 | 8.90 | 9.24 | 11.65 |
| `pulsations-scale` | 300 | 8.30 | 9.35 | 9.98 | 11.06 |
| `dock-three-streams` | 120 | 8.33 | 8.97 | 10.32 | 19.61 |
| `shell-single-page` | 120 | 8.34 | 8.98 | 9.38 | 9.94 |
| `pipelines-v4-scale` | 120 | 8.32 | 8.91 | 9.05 | 9.09 |
| `home-scale` | 280 | 8.34 | 9.37 | 9.82 | 9.90 |
| `forge-scale` | 320 | 8.39 | 10.00 | 11.07 | 15.70 |

Those runs passed (P99 at most 16.67 ms, P95 at most 4 ms over `idle`). The screens of this pass
are `logs-scale` and `companion-scale`.

**`review-large-diff` did not hold its limit**: 3 of its 5 runs failed, with P95 from 12.33 to
13.45 ms and P99 from 15.10 to 19.31 ms. The review was not changed here. Measured in turns with
the release binary of 2026-12-23 (six runs each, 720 frames), the two are the same: mean 9.76 ms
and P99 16.72 ms before, mean 9.82 ms and P99 16.06 ms now. It had passed with little room since 4C.

## Known limits

- The review of a large diff needs work of its own to hold its limit on every run.
- The first time the Companion opens on a real project its list waits for the search of the installed CLIs, which takes a few seconds. It was so before.
- The ring of a working agent in Pipelines uses the same shadow without blur, so it has never been seen.
- Not exercised with a real CLI or model.
