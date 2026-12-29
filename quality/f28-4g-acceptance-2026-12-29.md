# Feature 28 · 4G third finish and acceptance (12I)

Branch `feat/f28-camada-4-g8` from `0d54ff4`, PR #131. Windows 11 x64, 2,880 × 1,800 at 120 Hz.
Every launch was offline, on disposable data, with no provider CLI in reach.

## What the joint review found

All screens of Layer 4 were captured in the six profiles and both modes and read side by side.

| Where | Before | Now |
|---|---|---|
| Home of the demonstration | An empty reading of the database came late and emptied the panel and the pulse of the projects. Most Home captures since 12G show it | The reading on its way is dropped when the core is detached |
| Meters and steps in High Contrast | An empty bar read as full, and the step to come was stronger than the ones done | The rest is a 1 px line or a ring |
| Chosen run in four light looks | 4 to 9 apart from the canvas, against 13 to 19 for the row under the pointer | At least three quarters of the hover |
| Keyboard focus of rows, links and icons | A change of ground of 1.0 to 1.5 to 1 in about forty places | A 2 px ring, an underline or a stroke |
| Arrows in the lists of Settings | The ring went away at the first arrow, also in the list of profiles of 12F. The list of pages had no keyboard | The ring follows, and Tab takes each list as one stop |
| Settings opened again | Halfway down after the details had been open | From the top |
| Checkboxes and run squares | Circles in the round looks | Squares |
| Scope field | Five of them, one with the opposite meaning | One |
| Rounds on a cell of Pulsations | 2.3 to 3.1 to 1 | 4.5 to 1, and 7 to 1 in High Contrast |

## Evidence

Final code `d939a61`. Release `g8.exe`, 86,618,624 bytes, SHA-256
`8DC264CF79291E38097307013318395E06302106058E465EDF9570FAFB9E33C8`.

- **Full tier** (`target/test-tier/20261229-065210-full.json`, four threads, nothing else running):
  formatting, crate boundaries, Clippy, **4,789 of 4,789** tests with 34 skipped, and 7 doctests. One
  test of a pipeline that waits for a pull request went over its 90 s with the processor at 99 % and
  passed when repeated. It also passed alone in strict mode.
- **Strict**: `cargo nt --profile strict -E 'package(ikore-ui) & (test(/appearance/) | test(=agents_view::tests::agents_strings_are_english))'`, 117 of 117.
- **RED first**: the five first `finish3_*` tests failed for the reason they were written for (the
  meters, the four light looks, the plurals, the backdrops and the emptied Home).
- **GPUI structure** passed. Nothing changed outside `crates/ikore-ui`, `docs` and `quality`:
  `third_party/gpui`, `Cargo.lock`, `layout_tests.rs` and `agents_canvas` are as they were.
- **A real database**, with no QA variable: try, cancel, a save that fails in the database itself, a
  second try, closing, opening, `Restore defaults` cancelled and then applied. No write until Apply,
  one for Industrial and one for the return to the default.
- **The keyboard in the running app**: 45 steps of Tab over 18 screens, one capture for each. All that
  is in sight shows its focus. What is below the fold is item 7 of
  [the open items](f28-open-items.md).
- **The v4** was captured in 136 scenes before and after. What differs is the clock and the Home that
  now has its data.

### Release latency

The same machine as the 12H, without the Windows thread that held a processor then (11 % of the
processor in use before the first scenario). 1280 x 800, 400 samples for each scenario and 1,200 for the
two of appearance, against the binary of the 12H. Limits: P99 up to 16.67 ms, P95 up to 4 ms over the
idle of the same binary, 100 ms from a choice to its preview and 250 ms to Apply.

| Series | Passed | Highest P99 (ms) | Highest P95 over idle (ms) | Preview P95 (ms) | Apply P95 (ms) |
|---|---:|---:|---:|---:|---:|
| 12H, High Contrast, first | 19/19 | 13.28 | 2.23 | 10.07 | 26.06 |
| 12I, High Contrast, second | 19/19 | 12.58 | 1.86 | 11.44 | 24.94 |
| 12I, Ikore Default, first | 19/19 | 12.07 | 1.62 | 10.58 | 27.39 |
| 12H, Ikore Default, second | 19/19 | 13.55 | 2.20 | 10.19 | 26.53 |

This is the clean comparison the 12H could not make.

## The read-only review

One read-only agent reviewed the diff of 86 files, and each of its eleven points was checked in the
code. Those that were defects are corrected in `93414b4`: the ring lost with the arrows, rows held by a
least or a greatest height that moved with the ring, the dot of a timeline, changes that reached the v4,
a list that kept Tab, Escape that took the keyboard out of the modal, one sentence in the singular, and
four tests that would have passed with the defect.
