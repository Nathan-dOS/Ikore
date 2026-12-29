# Feature 28 · 4G · Profiles in Settings (delivery 12F)

Date: 2026-12-26, UTC-03:00. Windows 11 Home x64, 2880 x 1800 at 120 Hz, scale 225%.
Code: PR [#125](https://github.com/Nathan-dOS/Ikore/pull/125) (catalogue and saving, `026c04e`) and PR
[#126](https://github.com/Nathan-dOS/Ikore/pull/126) (the screen, `40010a9`), over `e782b97`.

The app still opens on the v4. The section is offered only by the demonstration and by its two
measures, until 12H.

## Tests

| What | Result |
|---|---|
| Full tier, PR #125 (`026c04e`) | 4,695 passed, 0 failed, 0 flaky, 34 skipped, and the doctests |
| Full tier, PR #126 (`40010a9`) | 4,717 passed, 0 failed, 34 skipped, and the doctests. 2 flaky, both end-to-end tests of the engine, green in strict mode |
| New | 42 more than the 4,675 of before: `appearance::{preferences, profile_tests, service_tests, shots}`, `settings_appearance_tests`, `performance_appearance` |
| Deliberate breaks | 13, one at a time: 5 of the service, 5 of the screen, 3 of what the review found. Each turned at least one test red |

## The app itself

`target/release/ikore.exe` of `40010a9`, a new folder, the pointer sent to its window:

1. Modern and Light, Apply with the first save refused: the look stays, and the foot says so.
2. Apply again: the whole window and its caption change.
3. Industrial, Apply, and the window closed in the same instant: exit code 0.
4. Another process on the same folder opens on Industrial, Light. `runtime_settings` has one
   `ui.*` row, `ui.appearance`; `ui.theme` was never written.

## Latency (`ADR-039`, `P11`)

Release, 1440 x 900, nothing else running. Limits: P99 16.67 ms, P95 at most 4 ms over idle
(8.99 to 9.12 ms); from a choice to the screen, P95 100 ms for the preview and 250 ms for Apply.

| Scenario | Frames | P95 | P99 | Choices | P50 | P95 | First |
|---|---:|---:|---:|---:|---:|---:|---:|
| `appearance-preview` | 1,000 | 10.76 | 15.20 | 124 | 9.2 | 12.7 | 205 |
| `appearance-preview` | 1,000 | 10.39 | 12.48 | 124 | 9.5 | 12.9 | 195 |
| `appearance-preview` | 2,000 | 10.03 | 10.98 | 249 | 9.4 | 10.9 | 217 |
| `appearance-apply` | 1,000 | 11.56 | 13.76 | 123 | 20.5 | 25.0 | 247 |
| `appearance-apply` | 1,600 | 11.56 | 13.36 | 198 | 20.4 | 26.8 | 249 |
| `appearance-apply` | 2,000 | 11.79 | 13.53 | 248 | 20.4 | 25.7 | 251 |
| `appearance-apply` | 2,000 | 11.97 | 13.86 | 249 | 23.1 | 38.8 | 214 |

The first choice after the app opens takes about 0.2 s: it includes the opening of the scenario and
letters that were never drawn. It is outside the percentiles, as the plan asks.

| Scenario, before and after | P95 | P99 |
|---|---|---|
| `shell-single-page` | 9.23, 9.54 | 9.48, 12.78 |
| `companion-scale` | 9.67, 10.16 | 10.26, 10.94 |
| `home-scale` | 9.47, 9.89 | 10.29, 10.58 |
| `rail-live` | 9.53, 9.82 | 10.08, 10.78 |

Private memory does not grow with the number of choices. The preview ends at 252 MB after 249 and
at 299 to 322 after 124. Apply settles at 311 to 315 MB; the same scenario without it stays at 208.
The difference is the letters of four looks kept by the text system.

## Pictures

- 72 of the preview (six profiles, two modes, three samples, details open and closed) on the final
  binary, and 23 of the other states, windows and surrounding looks while it was made.
- The v4, before and after: 7 screens in both themes. Only clocks and counters differ.
- `the_editor_fits_every_window` checks every profile and sample at 960 x 640, 1280 x 800 and
  1440 x 900.

## Limits

- GPUI has no accessibility tree here, so a screen reader gets neither the names of the options nor
  the result of a save. They are on screen, and the keyboard reaches everything.
- Applying changes typefaces, colours and shadows everywhere. Radii, contours and the inks of words
  in each screen follow in 12G and 12H, with the caches of the Workspace and the dark quota rings.
- Only the scale of this machine (225%) was seen.
