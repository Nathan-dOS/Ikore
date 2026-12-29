# Feature 28 Sublayer 4G: embedded typefaces (2026-12-26)

- **Branch**: `feat/f28-camada-4-g1`, base `5af18c2` (the Layer 4 integration with `main`, PR #123).
- **Policy**: offline, isolated `IKORE_DATA_DIR`, no model and no provider, no edit to `third_party/gpui`, nothing merged into `main`. Two departures: see "What read a real account".
- **Migration**: none.

## What it delivers

Twelve families, two for each of the six approved profiles, are compiled into the app and handed to
GPUI before anything is written. A screen asks for the typeface of a role and for the weight of the
emphasis, and the look in use answers. That look is still the v4, so nothing changes on screen.

| Profile | Interface | Code | Emphasis | Files |
|---|---|---|---:|---:|
| Ikore Default | Space Grotesk | IBM Plex Mono | 600 | 0.97 MB |
| Industrial | IBM Plex Sans | JetBrains Mono NL | 600 | 2.00 MB |
| Modern | Geist | Geist Mono | 600 | 1.33 MB |
| Compact | Source Sans 3 | Iosevka | 600 | 3.39 MB |
| Comfortable | Nunito Sans | Source Code Pro | 700 | 1.30 MB |
| High Contrast | Atkinson Hyperlegible Next | Cascadia Mono | 600 | 1.50 MB |

The origin, the version, the license and the SHA-256 of each file are in
[the record of origins](../crates/ikore-ui/assets/fonts/README.md).

## What was found on the way

- **Windows wrote 700 where 600 was asked.** Space Grotesk is not published in a fixed 600, and its
  variable file draws it without listing it. The test that compares the ink served with the file
  caught it. `scripts/prepare_typefaces.py` adds the name.
- **Iosevka weighs 11.5 MB a weight.** Cut to the characters the other five code typefaces have, it
  is 0.3 MB.
- **`=>` and `!=` would become one drawing** in JetBrains Mono and Iosevka. The official `NL` cut and
  the cut above leave them apart, so the caret and a copy stay letter by letter.
- **An outline of 2 px left a gap** where the scale of the screen rounds two layers apart. The layer
  now has the edges of the element.
- **Cascadia Mono came from Windows Terminal.** Without it, Windows showed code in Segoe UI. The
  embedded file is byte for byte the same.

A clean-context, read-only review returned ten findings. Eight were fixed here, one is in
[the open items](f28-open-items.md) (the licenses when only the binary is handed over), and one is
answered by the measures below (all families loaded at the start).

## What read a real account

Both only asked for the numbers of a plan. No model was called.

- `a_cli_that_fails_the_request_says_nothing_and_the_run_events_take_over`, from 4F, fell back to the
  sign-in reader of the test build when its fixture failed. It ran seven times on the developer's
  machine before the cause was found, and may have read the Claude plan each time. Fixed in PR #123.
- One capture was asked of an older binary that did not know the scenario, so the app opened for
  real, with an empty data folder, for a minute. A name that does not exist now stops the app.

## Cost

Release builds, 1440x900, on a machine doing nothing else.

| | Before | With the typefaces | Difference |
|---|---:|---:|---:|
| `ikore.exe` | 75.05 MB | 86.11 MB | +11.06 MB (14.7%) |
| The same, compressed | 28.97 MB | 34.12 MB | +5.15 MB |
| Private memory, median of 8 | 266.0 MB | 276.5 MB | +10.6 MB |
| From the start to a settled screen, median of 8 | 1,525 ms | 1,456 ms | none beyond the spread |

Handing the twelve families to Windows takes about 18 ms, once.

## Latency (`ADR-039`)

Before and after, alternated in one session. Limits: P99 up to 16.67 ms and P95 up to 4 ms above
the `idle` of the session. `idle` P95 stayed between 7.6 and 8.7 ms.

| Scenario | P99 before | P99 after |
|---|---:|---:|
| `shell-single-page` | 9.22, 9.72 | 9.52, 10.48 |
| `home-scale` | 11.00, 10.33 | 10.26, 10.22 |
| `pipelines-v4-scale` | 9.76, 9.76 | 9.48, 9.57 |
| `workspace-scale` | 11.93, 11.55 | 10.81, 11.89 |
| `notes-scale` | 9.89, 9.58 | 10.09, 10.47 |
| `review-large-diff` | 11.02, 13.45 | 10.41, 13.87 |
| `logs-scale` | 10.29 to 17.05 in 8 rounds | 10.29 to 14.45 in 8 rounds |

One round of `logs-scale` went over the limit, with the binary from before. With the typefaces of
Ikore Default and Compact, `pipelines-v4-scale`, `logs-scale`, `workspace-scale` and
`review-large-diff` stayed between 9.27 and 12.80 ms.

## Evidence

- **Focused**: 11 tests in `appearance`. With the embedded files left out, 5 fail, three of them with
  `font not found`, so this machine has none of those families installed.
- **Nothing changed on screen**: 14 scenarios in both themes, before and after, pixel by pixel. What
  differs is the clock and the running time of the demonstration.
- **Captures**: `4g-fonts` in the four quadrants at two sizes, and six real screens in both themes
  with each of the six pairs.
- **Protected backend tests**: the eight files stay as they were.
- **Full tier and CI**: recorded in the pull request.

## Not covered here

- The profiles cannot be chosen yet, and no palette, radius or shadow changes (12F to 12H).
- Text of the interface changes width with the profile. Against Segoe UI Variable, over twelve
  sentences of the app: Ikore Default 11.1% wider, Modern 6.3%, Industrial 2.9%, Comfortable 2.6%,
  High Contrast 0.7%, and Compact 5.1% narrower. With Ikore Default, a long name in the list of
  projects is cut a few letters earlier. The screens are adjusted when they move to the profiles.
- Cascadia Mono lists no weight 500: Windows answers with a neighbour, as before.
- Atkinson Hyperlegible Next has no Greek, no Cyrillic and little Vietnamese, and Space Grotesk no
  Greek and no Cyrillic. Windows writes those letters with Segoe UI.
- A Windows without Windows Terminal was not tried; the tests prove the embedded files answer first.
