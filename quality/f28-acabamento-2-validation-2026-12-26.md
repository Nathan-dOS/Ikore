# Feature 28 Layer 4 finishing pass 2: Workspace and Notes (2026-12-26)

- **Branch**: `feat/f28-camada-4-acabamento-2`, base `fd738ca` (the Layer 4 integration with 4D6, PRs #113 and #114).
- **Policy**: offline, isolated `IKORE_DATA_DIR`, no edit to `third_party/gpui`, nothing merged into `main`. No migration. One attempt to reach a provider happened by mistake and was refused; see [Known limits](#known-limits).

## What changed

No new function. Each state was set beside the v4 prototype and brought closer to it.

| Screen | Before | Now |
|---|---|---|
| Workspace, tree | Names in grey, no colour for data, logs and notebooks, a chosen file brought to any height. | Names read, a colour per type, whole rows under `Highlighted`, and a decision told as `044 Sky stars and host search`. |
| Workspace, ignored folder | Reading a file in it folded the folder. | It stays open, with the file lit. |
| Workspace, page | Code in a sentence was a tinted word; front matter a loose table; every part of a note the same. | Terminal letters on a soft ground, a `Properties` box, quiet parts, `Human notes` apart, a Star with the colour of its state. |
| Workspace, code | A colour drawn from the name of an agent. | The colour of its role, as in Logs, Pulsations and Pipelines. |
| Workspace, log | A line as it is written. | Columns, with a count per level. What is picked and copied is still the line. |
| Workspace, table | Numbers only. | A bar behind each number, and the result as a pill. |
| Workspace, API, notebook, drawing, archive | Lists and frames of different shapes. | Cards, `In`/`Out`, labels over the arrows on the ground of the canvases, a header and a picture that fits. |
| Workspace, panel | A bar per writer, `M` for every change, `1 sources · 0 manifests`. | One bar for the file, `+5 −1`, and nothing counted that is zero. |
| Notes, card | The glow of a note that is ready was never painted. | It is, and the red edge of a failure follows the corner. |
| Notes, conversation | Words larger than asked. | The size of the prototype. |
| Notes, small window | The last filter fell alone on a second line. | One line, with the sources told by their drawings. |
| Notes, reading that fails | "Reading the notes…" for ever. | Says so, with `Try again`. |
| Notes, old pinned note | Left the wall after 500 newer ones. | Stays. |

Causes worth keeping: GPUI rounds a text size to a whole pixel; a message sizes its words by the
rem, so a `text_size` around it does nothing; `uniform_list` never fills the bounds of its
children, so the top row is read from the offset; and a `notify` made while drawing is dropped.

## What the reviews found

**The 4D6 delivery**: the glow never painted, the reading that fails, the old pinned note, the
size of the conversation, and titles over nothing in the notebook. All fixed here.

**This delivery**: a clean-context, read-only review of the diff returned 15 findings and one
crash that was already there. All were checked in the code and fixed, each with a test where a
test can tell: the symbol in view never moved in a code file; repeated names lit the wrong row;
the log ate the sign that begins a word (`-1`), cut long modules and was measured on the interface
thread; the list of changes counted one frame late; titles of a note had lost their pencil; boxes
covered the words of an arrow; small words over a tint did not read on a light screen; and four
smaller ones. The crash: words picked in a page that an agent writes again could end inside a
letter of the new text, and a release build aborts.

**Walking the steps of the report** found that a folder Git ignores folded when a file in it was
read (from 4D4), and that each demonstration left the other screen of this pass without data.

## Evidence

- **Full tier** (`scripts/test-tier.ps1 -Tier full`, `NEXTEST_TEST_THREADS=4`): 4,594 tests, all passed, 34 skipped, 1 flaky (the CLI executor, away from these screens), green with `--profile strict`. It ran on `8dfec85`; after the last two fixes the 1,117 tests of the interface ran again and passed, and the CI of the pull request runs them all.
- **Gates**: formatting, crate boundaries, GPUI structure and Clippy with `-D warnings`.
- **Existing tests that changed**: none.
- **By hand**: mouse and keyboard on the real window, on the demonstration and on a small Git project with the real core: the log, the table, the code with its structure, a page written again under a pick, a capture and an adjustment (demonstration).
- **Visual QA**: 312 captures from the release binary, none failed: 68 states in dark and light, normal and reduced motion, at 1440x900, and 20 of them in dark and light at 1280x800, in `target/visual-qa/acabamento-2/final/`. They were set beside 56 states of the v4 prototypes rendered at the same size, over five rounds, with the state before this pass in `before/`.

## Latency (`ADR-039`)

Release binary, `1440x900`, 120 Hz display, no build or test running; reports in `target/stage6/ac2-*.json`.
In milliseconds. All passed (P99 at most 16.67 ms, P95 at most 4 ms over `idle`).

| Scenario | Samples | P50 | P95 | P99 | Maximum |
|---|---|---|---|---|---|
| `idle`, run 1 | 680 | 8.34 | 9.58 | 10.49 | 20.51 |
| `idle`, run 2 | 680 | 8.33 | 8.97 | 9.41 | 10.40 |
| `workspace-scale`, run 1 | 680 | 8.33 | 9.90 | 11.39 | 27.50 |
| `workspace-scale`, run 2 | 680 | 8.35 | 9.96 | 11.38 | 24.62 |
| `notes-scale`, run 1 | 680 | 8.33 | 9.68 | 11.70 | 16.08 |
| `notes-scale`, run 2 | 680 | 8.34 | 9.62 | 10.68 | 15.87 |
| `home-scale`, run 1 | 680 | 8.36 | 9.99 | 11.36 | 13.69 |
| `home-scale`, run 2 | 680 | 8.35 | 9.64 | 10.15 | 15.44 |
| `shell-single-page` | 80 | 8.42 | 9.33 | 10.54 | 10.54 |

An earlier measure of this pass, on `8dfec85`, was slower than the day of 4D6 (`notes-scale` had P99
9.88 ms then), and so was the Home, which did not change. The binary of the base and that one were
measured in turns, three runs each. They are the same:

| Scenario | Binary | Mean | P95 | P99 |
|---|---|---|---|---|
| `notes-scale` | `fd738ca` | 8.38 · 8.35 · 8.39 | 10.30 · 9.98 · 10.65 | 13.21 · 12.70 · 12.96 |
| `notes-scale` | `8dfec85` | 8.35 · 8.33 · 8.35 | 10.40 · 9.93 · 10.35 | 12.53 · 11.43 · 11.99 |
| `workspace-scale` | `fd738ca` | 8.61 · 8.83 · 8.36 | 11.37 · 12.50 · 10.53 | 14.22 · 16.38 · 13.55 |
| `workspace-scale` | `8dfec85` | 8.56 · 8.78 · 8.69 | 11.33 · 12.48 · 11.95 | 14.90 · 15.45 · 14.47 |

`shell-single-page` was run with 120 samples, as in the earlier records; with 720 its fixture is not
reported as ready, with good times (P99 9.83 and 10.50 ms).

## Second look, state by state (2026-12-26)

After the merge of PR #115 every state of the v4 prototypes was set beside the final build, the ones
without a capture of their own by hand (a stale Star, the menu of branches). Two things were left and
are fixed: the way out of an HTML page to the browser is the solid button it is in the prototype, and
the mark of a removed secret, one long word that ran out of the card of a new note, is read as
`[removed]`; what is kept does not change. One new test; the 99 tests of the two screens passed, and
the CI runs them all.

## Known limits

- **One request left the machine.** A note was captured on a real folder with the real core, with no CLI in `PATH` and no key in the environment. The app reads keys from the Windows credential store even with isolated data, and the Notes Scribe tried its API route: one request, refused with 401 in 457 ms, no tokens and no answer. Captures and adjustments were then used only on the demonstration. An isolated run that cannot reach a provider needs a switch of its own.
- The status of a decision beside its name, the groups of a Wiki by its `_Sidebar` and the `_Sidebar` beside a page are in the prototype and not in the app: they are functions, not finish.
- On a real folder the first listing waits for the search of the installed CLIs, as before.
- Not exercised with a real CLI or model.
