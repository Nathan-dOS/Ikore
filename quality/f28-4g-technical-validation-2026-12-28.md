# Feature 28 · 4G technical views and exceptions (12H)

## Technical views (`feat/f28-camada-4-g6`, Batch 3)

Baseline `fbdd4c9` (post-12G `feat/f28-camada-4`) on Windows 11 x64 (`2,880 × 1,800 @ 120 Hz`, `225%` physical DPI). Normal application launch remains on v4 until Batch 4 (`feat/f28-camada-4-g7`) completes 12H; profiles remain gated behind `demo-4g` and QA scenarios.

### Initial implementation and first two visual rounds

- The first seven tests caught an over-wide tab label (`89.18751` logical pixels in `88.25`), missing reverse drag, missing line breaks in source copy, and wrong code, author, warning, and recorded terminal colors. The active search match also failed at `1.78:1` in Default Light and now reverses warning word ink and surface.
- The first fast run caught two non-English literals in a test fixture. The fixture now uses an English draft and retains both Unicode code points in the clipboard sample. All ten technical cases plus the language guard passed in strict mode.
- The `64 px` tab stress case exposed a `99.74 px` extension, and the agent reading band reduced Default Light comment contrast to `4.474:1`. Tabs keep the full path in the tooltip and preserve as much of the suffix as fits, with the profile ID included explicitly in the measurement cache key. The reading band uses `5%` agent ink in light mode and `10%` in dark mode (all pairs `>= 4.560:1` standard, `> 7:1` High Contrast).
- The `4d4-selection` fixture selects four lines in reverse and checks the actual clipboard (`90/90` strict appearance + English tests passed in `45.206 s` before clean-context review).
- Captures on `g6.exe` (`d4faf9e3...`) and `g6b.exe` (`86,587,904` bytes, SHA-256 `1072430EC0D1C2B90E86E489F9AE88EEEEFD0B331F968D7713E371926C933D5D`):
  - `techOne` (`528` PNGs) + `techExtraOne` (`96` PNGs): `26` technical scenes × `6` profiles × `4` quadrants at `1280 × 800` (`100%` simulated scale).
  - `previewOne` (`432` PNGs across `960 × 640`, `1280 × 800`, `1440 × 900` at `150%` simulated scale, plus `redoModern` confirming the transient Modern Light 960×640 frame had `0.00%` motion diff on rerun).
  - `techTwo` (`648` PNGs across `27` technical scenes × `6` profiles × `4` quadrants at `1280 × 800`, `100%` simulated scale).
  - `dpi6-125`, `dpi6-150`, `dpi6-200` (`48` PNGs total: `4d4-edit`, `4d4-selection`, `4d3-terminal`, `4d4-narrow` at `960 × 640` in Comfortable and High Contrast across `125%`, `150%`, and `200%` simulated scales).
- Prior full suite on `g6b` (`target/test-tier/20261228-111402-full.json`): `4,753 / 4,753` passed (`34` skipped, `7/7` doctests, `4/4` external flaky `cli_executor` tests passed in `g6b-full-strict.log`).

### Clean-context code review and RED → GREEN fixes

A read-only clean-context review of the complete Batch 3 diff (`fbdd4c9..working-tree`, 27 modified files + validation record) confirmed **15 real defects** across contrast (T11), 2 px outlines/focus/dividers (T09/T10), and gutter geometry. Every defect was reproduced and locked with regression tests (`appearance_lote3_review_*`, starting from genuine RED failures: `3.3479 < 4.5` on `pill_ink(gray)` and `+4 px` keyboard-focus width shift `82 px → 86 px` on `logs-surface-blocks`):

1. **`agent_console/view.rs` (`output_line_ink`):** wrapped stdout `terminals_tab::line_ink(line)` in `theme::words(...)` so warning lines no longer paint raw `warning.mark` (`3.03–3.92:1` in Light, `4.95–5.65:1` in HC Light).
2. **`workspace_v4/view_bars.rs` (`notice_strong_ink`, `notice_ground`):** applied `theme::words(...)` to the `stale` (`amber`), `aside` (`needs`), and `truncated` (`warning`) notice strips.
3. **`workspace_v4/view.rs` (`tree_file_name_ink`, `tree_change_ink`):** applied `theme::words(...)` to modified `"M"` badges and modified filenames (`mix(words(tint), text, 0.8)`), and gated `.opacity(0.6)` on `dim` branch rows to `is_v4()` so profiled `dim` rows stay legible at full opacity via `theme::text_subtle()`.
4. **`workspace_v4/read_code.rs` (`data_row_ink`):** reverted `data_tree` `RowKind::Word` / `RowKind::Number` to `theme::words(theme::purple())` / `theme::words(theme::amber())`, eliminating `< 4.5` / `< 7.0` failures of `p.code.keyword` on `accent_soft()` in 5 of 6 Dark profiles.
5. **`workspace_v4/read_code.rs` (`log`, `log_error_ground`):** switched Workspace `.log` error rows to `theme::diff_ground(theme::danger(), ...)` and replaced the hardcoded `48.0 px` line-number width with `number_width(doc.line_count())`.
6. **`logs_v4/run.rs` (`play_button_frame`):** replaced `.control_edge(None)` on `logs-play` with `.control_space(0., 0., theme::accent())` so the static 2 px overlay no longer hides the keyboard focus ring in Industrial and High Contrast.
7. **`logs_v4/explore.rs` (`slot_chip`, `pattern_row`):** moved `.control_edge(None)` after `.when(many, |chip| chip.border_dashed())` to preserve dashed multi-value slot chips in 2 px profiles, and gated `.divider(Side::Bottom)` on `!open` to remove the stray 1 px line under expanded pattern rows in High Contrast.
8. **`theme.rs` (`pill_ink`, `pill_ground`) + `workspace_v4/{panel,read_page,read_other}.rs`:** mapped `pill_ink(gray())` to `text_muted()` in non-v4 profiles and replaced runtime `0.16` surface mixes on Star and OpenAPI badges with approved opaque soft fills (`pill_ground`), resolving `gray` failures across all 12 looks and HC Light `needs` (`6.934 < 7.0`).
9. **`widgets.rs` (`ringed_padded`) + `logs_v4/{mod,explore,run}.rs`:** replaced `logs_v4`'s `px(10.0)` padding override on `widgets::ringed` with `ringed_padded(..., 10.0, 0.0)` so 2 px focus rings deduct from `10 px` to `8 px` with zero width shift (`82 px → 82 px` across all 6 profiles).
10. **`workspace_v4/read_page.rs` (`ws-coordinate`):** changed `.control_edge(None)` to `.control_edge(Some(theme::accent()))` so coordinate chip hover borders remain visible in 2 px profiles.
11. **`workspace_v4/search.rs` (`selected_hit_ground`):** switched selected search-hit background to `theme::accent_soft()` in profiles (preserving `mix(text, surface_raised, 0.10)` in v4).
12. **`logs_v4/run.rs` (`body_button_frame`) + `review_view.rs` (`hitl_button_frame`):** adopted `.button_space(8., 0.)` / `.button_space(10., 0.)` for 2 px outline and focus-ring parity.
13. **`workspace_v4/read_code.rs` (`DiffRowView::Head`, `table_view`):** replaced `.border_t_1().divider(Side::Bottom)` with symmetric `.divider(Side::Top).divider(Side::Bottom)`.
14. **`workspace_v4/pick.rs` (`dressed`):** upgraded selected Markdown links (`theme::accent()`) over `p.picked` to `theme::accent_hover()` in profiles, resolving Default Light `4.467 < 4.5`.
15. **`review_view.rs`:** switched `failure-target-*`, `review-source-toggle`, `review-copy-document`, and `review-retry` from `.card_corners()` to `.control_corners()`.

### Post-fix verification, recapture (`techFix`), and clean `full` suite (`g6c.exe`)

- **Structure & focused strict suite:** `scripts/check-gpui-structure.ps1` passed; `cargo nt --profile strict -E 'package(ikore-ui) & (test(/appearance/) | test(=agents_view::tests::agents_strings_are_english))'` passed **`94 / 94`** (`49.613 s`, zero compiler warnings).
- **Fast tier (`target/test-tier/20261228-124214-fast.json`):** `fmt`, crate boundaries, Clippy `-D warnings`, and **`1,236 / 1,236`** passed (`10` skipped, `0` failed, `0` flaky, `352.281 s`).
- **Affected tier (`target/test-tier/20261228-124846-affected.json`):** `fmt`, crate boundaries, Clippy `-D warnings`, **`1,244 / 1,244`** passed (`2` skipped, `0` failed, `0` flaky, `378.919 s`), plus **`7 / 7` doctests** (`18.9 s`).
- **Rebuilt release binary (`g6c.exe`, `cargo build --locked --release -p ikore-app`, `1,213.37 s`):** `86,591,488` bytes, SHA-256 `32CC68A0E28F256C2A1FDA0BC7EF2E479787EA0091F33B0FCDC0786A5CF0B2C5` (preserved at `target/visual-qa/12H/g6c.exe`).
- **Targeted visual recapture (`techFix` on `g6c.exe`):** `13` affected scenes (`4d4-data`, `4d4-api`, `4d4-csv`, `4d4-log`, `4d4-branch-diff`, `4d4-changes`, `4d4-note`, `4d4-search`, `4d3-explorer`, `4d3-run`, `4d3-live`, `4b-terminals`, `4c-review`) × `6` profiles × `4` quadrants at `1280 × 800` (`150%` simulated scale) = **`312 / 312` unique PNGs**, audited via `audit.py` with `0` flags and visually verified (crisp dashed 2 px variable slots, opaque soft pills, clean `.log` error rows, full-opacity branch-diff tree, `accent_soft` search hits, 2 px review buttons).
- **Clean isolated `full` suite (`target/test-tier/20261228-133642-full.json`, `NEXTEST_TEST_THREADS=4`, `242.36 GB` free):** `fmt` (`13.9 s`), crate boundaries (`0.5 s`), Clippy `-D warnings` (`10.8 s`), **`4,757 / 4,757` passed** (`34` skipped, `0` failed, `1,841.496 s`) + **`7 / 7` doctests** (`30.4 s`). Zero flaky tests in `ikore-ui`. The `6` external Windows host flaky tests (`git_tool::tests::f2_app_branch_commit_parks_another_queued_pulsation`, `claude_run_past_its_output_ceiling_is_killed_and_its_partial_usage_recorded`, `canvas_cli_offer_requires_consent_and_publishes_one_localized_drawing_on_all_backends`, `the_companion_says_what_an_agent_is_doing_and_links_where_it_read_it`, `integrated_note_to_implementation_fences_the_approval_event_across_restart`, `integrated_charge_yields_to_implementation_and_applies_only_accepted_rules_at_close`) passed **`6 / 6`** sequentially under `cargo nt --profile strict --test-threads 1 --no-fail-fast` (`175.793 s`).
- **Protected files & scope check (`git diff fbdd4c9`):** empty diff confirmed across all 8 protected 0A files, `layout_tests.rs`, `agents_canvas/tests.rs`, `third_party/gpui`, and all Batch 4 (`observatory_v4/`, `pulsations_v4/`, `quota_ring/`, `live_icon/`, `visual_qa.rs`) files.

### Release latency (paired rounds, all attempts preserved)

All measurements ran offline on the same Windows machine (`2,880 × 1,800 @ 120 Hz`, `1280 × 800` logical client, `High Contrast`, `30` warmup frames, `400` samples or `1,200` for `appearance-*`). Reference binary: `target/visual-qa/12H/base.exe` (`86,565,888` bytes, SHA-256 `83E294EADCDD7596DF476C7717CB00B445BAD22275EBBAA33C00358217106C51`). Raw JSONs for every attempt (failed noisy rounds and clean rounds) remain preserved under `target/stage6/12h/` and summarized in `target/visual-qa/12H/latencias.csv`.

#### Earlier noisy / non-clean attempts (preserved)

- **`base-01` vs `g6-01` (2026-12-28 08:46–08:50 UTC−03, `base.exe` vs `g6b.exe`, 19 scenarios):** technical scenarios (`workspace-scale`, `logs-scale`, `review-large-diff`, `agent-dock-streams`, `appearance-preview`, `appearance-apply`) passed on both, while background noise caused `shell-single-page` (`base` P99 `17.68 ms` / `g6b` `17.74 ms`), `forge-scale` (`base` P95 `13.52` / `g6b` P95 `14.18`, P99 `18.84`), `pulsations-scale` (`base` P95 `13.68` / `g6b` `13.53`), and `base` `dock-three-streams` (`P99 28.94 ms`) to miss ADR-039 thresholds.
- **`base-02` vs `g6-02` and `base-default` vs `g6-default` (08:50–08:55 UTC−03, 8 scenarios):** `shell-single-page` failed on both `base.exe` (`P99 20.07` / `18.15 ms`) and `g6b.exe` (`17.61` / `18.29 ms`); `forge-scale`, `pulsations-scale`, and `g6-02` `appearance-apply` (`P95 13.49` vs `idle 9.28 + 4.00`, choice P95 `28.07 ms ≤ 250 ms`) also showed transient misses under the same host load.
- **`base-clean` vs `g6c-clean` (11:12–11:15 UTC−03, idle CPU `4%`, `base.exe` vs `g6c.exe`, 11 scenarios):** `base.exe` passed `11 / 11` and `g6c.exe` passed `10 / 11` (all technical scenarios, `shell-single-page` `P95 9.08 / P99 9.27`, `pulsations-scale` `9.58 / 10.51`, `dock-three-streams` `9.98 / 11.05`, `appearance-preview` `10.40 / 12.32` choice `13.86 ms`, and `appearance-apply` `12.58 / 14.35` choice `25.92 ms` passed; only `forge-scale` missed `idle + 4` by `0.49 ms` at `P95 13.66` with `P99 14.91 ms` lower than `base.exe`'s `16.05 ms`).

#### Clean final paired round (`base-clean-2` vs `g6c-clean-2`, 2026-12-28 11:15:43–11:18:11 UTC−03, idle CPU `5%`)

| Scenario | Base P95 (ms) | Base P99 (ms) | `g6c` P95 (ms) | `g6c` P99 (ms) | `g6c` Choice P95 (ms) | Verdict |
|---|---:|---:|---:|---:|---:|---|
| `idle` | 9.18 | 9.58 | 9.23 | 9.65 | — | PASS |
| `shell-single-page` | 9.15 | 10.03 | 8.99 | 9.17 | — | PASS |
| `forge-scale` | 11.99 | 14.04 | 12.58 | 14.76 | — | PASS |
| `pulsations-scale` | 9.50 | 9.87 | 9.59 | 10.03 | — | PASS |
| `dock-three-streams` | 11.49 | 12.61 | 10.08 | 11.39 | — | PASS |
| `workspace-scale` | 10.53 | 12.38 | 10.57 | 12.04 | — | PASS |
| `logs-scale` | 9.36 | 12.19 | 9.50 | 11.46 | — | PASS |
| `review-large-diff` | 10.99 | 12.02 | 9.58 | 10.64 | — | PASS |
| `agent-dock-streams` | 9.85 | 10.20 | 9.81 | 9.99 | — | PASS |
| `appearance-preview` | 10.58 | 12.50 | 10.40 | 12.19 | 13.05 (`149` choices, ≤ 100 ms) | PASS |
| `appearance-apply` | 12.67 | 14.89 | 12.25 | 14.29 | 25.00 (`149` choices, ≤ 250 ms) | PASS |

All `11 / 11` base and `11 / 11` candidate (`g6c.exe`) scenarios passed **ADR-039** (`P99 ≤ 16.67 ms`, `P95 ≤ idle + 4.00 ms`, worst `P99 = 14.76 ms`, worst `P95 − idle = +3.35 ms`) and **P11** (`appearance-preview` choice `P95 = 13.05 ms ≤ 100 ms`, `appearance-apply` choice `P95 = 25.00 ms ≤ 250 ms`), with `fixtureReady = true` throughout and no reproducible latency regression versus `base.exe`.

## Exceptions and normal launch (`feat/f28-camada-4-g7`, Batch 4)

The integration base is `df40334` (#129). The exception migration in `d782691` and normal launch in `d013ca6` include the fixes from the clean-context review. All 350 UI source files were classified, with 21 residual live consumers migrated. The two commits passed 371 strict checks, GPUI structure, script tests and the affected tier (1,260 tests and seven doctests). The incremental changes below address two defects seen during release captures.

### Native visual checks

- Frozen `g7.exe`, 86,680,064 bytes, SHA-256 `869679C243E651C5416DDACEF900594EE7EFDE27FD8E53DB7318F7CE147CBB18`, built with `cargo build --locked --release -p ikore-app`. QA data was offline, with the core detached except for the separate launch test.
- Six profiles, both modes and both motion settings at 1280 × 800 logical. Two rounds of 14 primary scenes (336 each), 26 edge scenes (624 then 312 with normal motion per 4G-4l), and 72 pointer captures per round for Claude, Antigravity and the rail. The night sky stays dark under Light. Completed lane marks are neutral and orange marks a decision. Gallery and inventory samples cover the other live icons, workspace selection, learning, notifications, pipelines, component and review screens, Settings, Forge and the floating Companion.
- `audit.py` checks manifests, dimensions, color presence, versions, motion and core flags. `compare.py` samples every fourth pixel on each axis and counts a change above 12 levels in any channel. Review used the rendered images alongside their references. Of 336 primary pairs, five timeline pairs reflected time shifts and one Compact Dark reduced replay was incompletely printed. Repeating the replay on the same build gave 0.02% changed samples versus round one. Another incomplete print of the long Default Light timeline was recaptured with 0.04% difference between motion settings. Of 312 edge pairs, 21 crossed 2% in time-dependent Pulsations views and one Modern Light signed-out pair changed outside the card and rings. The card and ring regions matched exactly.
- 144 additional captures at simulated 100%, 125%, 150% and 200% scale, including the editor, narrow controls, observatory, timeline, floating Companion and quota. The 2 logical pixel outline had 2, 2, 3 and 4 solid physical rows, with fractional coverage at 125%. The lowest inner stroke contrast against its hover marker was 3.1181:1 across 96 captures. The thin Antigravity bar reached at least 3.1003:1 against the three tested surfaces across 72 cards.
- A separate debug harness (`g7-quota.exe`) changed only demo inputs in a disposable copy of `visual_qa.rs`. The 349 other UI files were byte-identical to the source snapshot. Two sets of 96 captures covered zero, one, three and five CLI inputs. Claude at 30% leaves the center clear and 29.9% displays 29. Two zero-CLI Industrial Dark pairs differed by 7.27%, concentrated in the console background, with no changed samples above threshold in the quota region. No provider ran.

### Rail regression

A real mouse hover in both rounds obscured part of Forge's label. `appearance_rail_tips_clear_the_labels_without_moving_the_buttons` first failed at x = 38 inside a 74 px rail. A pointer-only inset now places the tooltip outside the rail in the six profiles. The test passed with three horizontal positions on Forge, Vault and Settings in two window heights. Focused keyboard tooltips and compatibility v4 retain their original placement. No GPUI changes.

The focused strict selection passed 111/111. The fast tier passed 1,253/1,253 (`20261228-200557-fast.json`). `forge_v4_tests::a_few_words_become_a_feature_in_its_wave` retried once under capture load, at the wall-clock `light_of` assertion in `forge_v4_tests.rs:414`. The affected tier against `df40334` passed 1,261/1,261 without retries plus seven doctests (`20261228-202021-affected.json`).

The isolated strict retry of the Forge test passed 1/1. Release G7b (86,686,720 bytes, SHA-256 `BADA9E577352B37CCD433A5E618A3466E1BCAE6D0C1AE2104B473C024887F050`) passed two sets of 24 rail hover checks. At 100% the left edge of the tooltip was five pixels past the rail, with at most 1.56% changed samples between rounds. Settings, an attention badge and a narrow Pulsations hover accounted for 72 more captures. Another 12 covered Industrial and High Contrast at 125%, 150% and 200%.

### Timeline regression

On the weekly view in High Contrast Dark the last date read “Tue 2” instead of “Tue 29”. The previous ten-pixel threshold ignored label width and the four-pixel offset. `appearance_ruler_never_paints_a_partial_date_or_clock_at_the_right_edge` reproduced this in Default Light at x = 898 on a 936 px ruler. It passed after measuring the actual shaped label. The tick remains visible. Tests cover dates, times, exact fits and a quarter pixel of overflow, both modes, all six profiles and unchanged v4 compatibility.

The focused strict selection passed 76/76. Fast passed 1,254/1,254 (`20261228-211840-fast.json`). Affected against `df40334` passed 1,262/1,262 plus 7 doctests (`20261228-212544-affected.json`). Neither tier needed retries. The frozen release `target/visual-qa/12H/g7c.exe` is 86,687,232 bytes, SHA-256 `02F536AEBB6AAA4C1F4C0A979AF06524566C18FC9F4BE899ADBFEE2E093E8782`, built with `cargo build --locked --release -p ikore-app`.

### Persistence (T05)

Normal starts used a disposable IKORE_DATA_DIR and local homes, a system-only PATH, disabled quota endpoints and no QA, profile or theme override. After database creation, SQLite triggers recorded all inserts, updates and deletes on `runtime_settings`. In the final run, PID 36024 showed Default Dark with zero appearance writes. After seeding only `ui.theme=light`, PID 19480 showed Default Light. Previewing Industrial left the active profile unchanged and did not write either appearance key. Apply inserted only `ui.appearance` (Industrial Light, schema and profile version 1). PID 34080 reopened in Industrial Light with Apply disabled, still one write total. The legacy theme value and timestamp stayed intact. Visit and activity keys changed independently. Eight native windows were checked against the log. The same procedure also passed on G7 and G7b.

### Final image checks

- Two 432-state preview rounds at 150% cover three window sizes, previews of Runs, Logs and Diff, Details on and off, both modes and motion settings and six profiles. G7c's `previewRelease` had 432 unique captures, no retries. All 11 sheets were checked. A partial print in the original Modern Light 960 × 640 reduced Diff Details baseline accounted for the only pair above 2% (3.68%). Comparing with the same scene recaptured on that baseline gave 0.40%. The 216 motion pairs differed by at most 0.27%. Intermediate runs on G7 and G7b differed from G7c by at most 0.99% and 0.78% respectively.
- G7c repeated eight Pulsations views twice across all 24 profile, mode and motion combinations (192 + 192). Of 192 pairs, seven large histories, two hovers and a day view exceeded 2% (max 2.30%). Reviewing these cases showed the advancing time window. Across the ten pairs, 90.87% to 98.66% of changed pixels were inside the moving timeline. Full-resolution comparisons of the right edge and 16 additional narrow captures at four scale factors showed either a complete label or the tick alone. The six delivery comparisons all use G7c.

### Full regression on the G7c tree

With 232 GiB free, no other builds or captures and `NEXTEST_TEST_THREADS=4`, `scripts/check-gpui-structure.ps1` and `scripts/test-tier.ps1 -Tier full` passed, including format, crate boundaries and Clippy. Report `20261228-222150-full.json` has 4,775/4,775 nextest cases, 34 skipped and 7/7 doctests. The source state was `d013ca6` with both visual fixes in the working tree. The eight 0A §6 files, `layout_tests.rs`, `agents_canvas/tests.rs` and `third_party/gpui` have empty diffs against `fbdd4c9`.

Three unchanged non-UI tests retried once and then passed again under `cargo nt --profile strict --test-threads 1` in 38.446 s. The first attempts failed for the following reasons.

- `git_tool::tests::p5_backfill_p6_already_in_head_p7_skip_and_g3_user_staged_preserved` saw a ResumeThread suspend count of 2 instead of 1.
- `claude_run_past_its_output_ceiling_is_killed_and_its_partial_usage_recorded` saw a CLI timeout before the output budget.
- `canvas_cli_offer_requires_consent_and_publishes_one_localized_drawing_on_all_backends` saw zero Codex drawings instead of one.

CLI tests used local doubles. No live providers ran.

### Paired latency on Windows (28 December, UTC−03)

Compared the frozen post-12G `base.exe` with `g7c.exe` using `scripts/benchmark-ui-latency.ps1` without parallel builds, tests, captures or measurements. Native screen 2880 × 1800 at 120 Hz, Windows scale 225%, requested 1280 × 800, reported GPUI viewport 1280 × 779.11. Each 400-frame run retains 370 after warmup. Appearance uses 1,200 frames with 1,170 retained. Each binary has its own idle baseline. Checks use unrounded P95 ≤ idle + 4 ms and P99 ≤ 16.67 ms. P11 uses warm choice P95 ≤ 100 ms for preview and ≤ 250 ms for Apply, at least 100 observations each. Apply changes profiles and ends on Compact.

Preflight 1 waited five minutes (50 samples, 19.1–30.6% host CPU) and launched no benchmark. A Windows System thread later occupied 99% of one logical processor at rest. This was still present after an hour. The first six pairs below do not establish a low-load pass. Pairs 2 and 3 use normal scheduling. Pair 4 reverses the binaries with Forge immediately after idle and an 80-second rest per binary. Pair 5 is diagnostic only, limiting the harness and its children to logical processors 0, 2, 4–7. This made results worse. The original affinity was restored. Pair 6 uses Ikore Default. Pair 7 returns to High Contrast on all eight processors, with a minute of rest before each binary. All other pairs request High Contrast. No machine settings or thresholds were changed.

¹ Each choice column gives warm P95 in ms, first operation in ms and observation count. Frame times and deltas are in ms. All fixtures were ready. Every raw result remains in `target/stage6/12h/<series>/<scenario>.json`. The evidence package includes the raw measurements, idle preflights and `latencias.csv`.

| Series | Passed | Max P99 | Max P95 above idle | Preview¹ | Apply¹ | ADR-039 misses |
|---|---:|---:|---:|---:|---:|---|
| `base-g7c-2` | 17/19 | 18.190 | 4.493 | 12.746 / 251.090 / 149 | 25.577 / 297.431 / 149 | dock-three-streams, forge-scale |
| `g7c-2` | 18/19 | 15.618 | 5.564 | 13.606 / 265.203 / 149 | 26.098 / 298.866 / 149 | forge-scale |
| `base-g7c-3` | 18/19 | 15.562 | 4.482 | 13.521 / 272.370 / 149 | 27.659 / 345.274 / 149 | forge-scale |
| `g7c-3` | 18/19 | 16.767 | 6.143 | 13.316 / 272.637 / 149 | 27.181 / 151.701 / 149 | forge-scale |
| `base-g7c-4` | 18/19 | 15.630 | 4.068 | 13.310 / 229.614 / 149 | 28.883 / 158.515 / 148 | forge-scale |
| `g7c-4` | 18/19 | 20.396 | 5.385 | 13.546 / 260.306 / 149 | 27.770 / 148.848 / 147 | forge-scale |
| `base-g7c-5` | 15/19 | 20.128 | 8.482 | 15.810 / 239.690 / 149 | 28.787 / 291.293 / 149 | appearance-apply, appearance-preview, companion-scale, forge-scale |
| `g7c-5` | 14/19 | 21.069 | 9.718 | 16.063 / 274.112 / 149 | 31.330 / 129.376 / 148 | appearance-apply, appearance-preview, companion-scale, dock-three-streams, forge-scale |
| `base-g7c-6-default` | 18/19 | 14.983 | 4.575 | 12.982 / 200.230 / 149 | 28.206 / 308.629 / 148 | forge-scale |
| `g7c-6-default` | 18/19 | 16.281 | 4.621 | 12.791 / 237.466 / 149 | 25.433 / 112.833 / 148 | forge-scale |
| `base-g7c-7` | 18/19 | 16.701 | 4.668 | 12.231 / 241.409 / 149 | 26.074 / 350.428 / 148 | forge-scale |
| `g7c-7` | 18/19 | 15.606 | 4.555 | 13.452 / 78.886 / 149 | 29.645 / 118.081 / 148 | forge-scale |

#### Pair 7 on the original scheduler

| Scenario | Base P95 | Base P99 | G7c P95 | G7c P99 | G7c P95 above idle | Result (base / G7c) |
|---|---:|---:|---:|---:|---:|---|
| `idle` | 9.072 | 9.428 | 8.928 | 9.266 | — | ✓ / ✓ |
| `agent-dock-streams` | 9.122 | 9.544 | 9.180 | 9.589 | 0.252 | ✓ / ✓ |
| `agents-canvas-physics` | 9.399 | 9.694 | 9.154 | 9.633 | 0.226 | ✓ / ✓ |
| `appearance-apply` | 12.189 | 14.216 | 12.233 | 13.704 | 3.305 | ✓ / ✓ |
| `appearance-preview` | 10.414 | 11.903 | 11.547 | 12.885 | 2.619 | ✓ / ✓ |
| `companion-scale` | 10.096 | 11.436 | 10.352 | 11.273 | 1.424 | ✓ / ✓ |
| `dock-closed` | 9.038 | 9.419 | 9.004 | 9.728 | 0.076 | ✓ / ✓ |
| `dock-three-streams` | 10.099 | 11.866 | 11.489 | 15.029 | 2.560 | ✓ / ✓ |
| `forge-scale` | 13.740 | 16.701 | 13.483 | 15.606 | 4.555 | ✗ / ✗ |
| `home-scale` | 9.890 | 10.379 | 9.867 | 10.818 | 0.939 | ✓ / ✓ |
| `logs-scale` | 9.794 | 11.568 | 9.976 | 12.657 | 1.048 | ✓ / ✓ |
| `notes-scale` | 9.651 | 10.401 | 9.538 | 10.225 | 0.610 | ✓ / ✓ |
| `observatory-scale` | 9.250 | 10.111 | 9.492 | 10.095 | 0.564 | ✓ / ✓ |
| `pipelines-v4-scale` | 9.032 | 9.695 | 9.217 | 9.941 | 0.289 | ✓ / ✓ |
| `pulsations-scale` | 9.755 | 10.758 | 9.737 | 10.381 | 0.809 | ✓ / ✓ |
| `rail-live` | 9.781 | 10.199 | 9.809 | 10.287 | 0.881 | ✓ / ✓ |
| `review-large-diff` | 9.669 | 10.175 | 9.904 | 11.352 | 0.976 | ✓ / ✓ |
| `shell-single-page` | 9.335 | 10.783 | 9.287 | 9.841 | 0.359 | ✓ / ✓ |
| `workspace-scale` | 9.793 | 12.139 | 10.495 | 12.605 | 1.567 | ✓ / ✓ |

Both releases passed 18/19. Forge exceeded the relative P95 budget by 0.668 ms on the baseline and 0.555 ms on G7c. Both warm appearance operations met P11 in every pair. This is a failed frame-time gate for Forge on both binaries. See the final pairs and host caveat below.

### Final paired runs · 28 December 2026

The 25-minute wait before pair 8 recorded 100 host samples. The smaller window in pair 8 was a size control. Both binaries passed 19/19 at 960 × 640. Pair 9 returned to 1280 × 800, High Contrast, default scheduling, the same releases, scene counts and thresholds. Before each scenario a separate six-second preflight waited for user CPU ≤ 6% and total CPU ≤ 24%. It ended before the app started. These checks do not guarantee low load throughout the run.

| Series | Passed | Max P99 | Max P95 above idle | Preview¹ | Apply¹ | ADR-039 misses |
|---|---:|---:|---:|---:|---:|---|
| `base-g7c-8-narrow` | 19/19 | 12.060 | 1.118 | 9.321 / 193.393 / 149 | 33.051 / 266.356 / 147 | — |
| `g7c-8-narrow` | 19/19 | 12.422 | 1.253 | 9.564 / 230.802 / 149 | 27.161 / 233.207 / 149 | — |
| `base-g7c-9` | 14/19 | 56.009 | 16.685 | 16.995 / 220.081 / 149 | 56.356 / 291.251 / 149 | appearance-apply, appearance-preview, dock-three-streams, forge-scale, rail-live |
| `g7c-9` | 19/19 | 14.383 | 3.187 | 11.954 / 246.979 / 149 | 27.994 / 242.610 / 149 | — |

#### Pair 9 at the reference size

| Scenario | Base P95 | Base P99 | G7c P95 | G7c P99 | G7c P95 above idle | Result (base / G7c) |
|---|---:|---:|---:|---:|---:|---|
| `idle` | 9.064 | 9.508 | 9.167 | 9.447 | — | ✓ / ✓ |
| `agent-dock-streams` | 9.177 | 9.528 | 9.377 | 9.902 | 0.210 | ✓ / ✓ |
| `agents-canvas-physics` | 9.176 | 9.906 | 9.339 | 9.742 | 0.172 | ✓ / ✓ |
| `appearance-apply` | 25.749 | 56.009 | 12.338 | 14.383 | 3.171 | ✗ / ✓ |
| `appearance-preview` | 13.311 | 26.386 | 10.199 | 11.628 | 1.032 | ✗ / ✓ |
| `companion-scale` | 11.836 | 12.864 | 10.380 | 11.969 | 1.214 | ✓ / ✓ |
| `dock-closed` | 9.072 | 9.789 | 9.117 | 9.609 | -0.050 | ✓ / ✓ |
| `dock-three-streams` | 16.526 | 22.995 | 11.329 | 14.260 | 2.162 | ✗ / ✓ |
| `forge-scale` | 14.504 | 17.976 | 12.354 | 14.044 | 3.187 | ✗ / ✓ |
| `home-scale` | 10.072 | 10.949 | 10.236 | 10.779 | 1.069 | ✓ / ✓ |
| `logs-scale` | 10.467 | 12.029 | 10.366 | 12.674 | 1.200 | ✓ / ✓ |
| `notes-scale` | 10.041 | 10.481 | 9.940 | 10.576 | 0.773 | ✓ / ✓ |
| `observatory-scale` | 10.165 | 11.036 | 9.588 | 10.014 | 0.421 | ✓ / ✓ |
| `pipelines-v4-scale` | 9.387 | 9.702 | 9.117 | 9.517 | -0.050 | ✓ / ✓ |
| `pulsations-scale` | 9.410 | 10.333 | 9.721 | 10.157 | 0.554 | ✓ / ✓ |
| `rail-live` | 16.947 | 33.865 | 9.999 | 10.431 | 0.833 | ✗ / ✓ |
| `review-large-diff` | 10.772 | 12.950 | 10.999 | 12.940 | 1.832 | ✓ / ✓ |
| `shell-single-page` | 9.153 | 9.365 | 9.199 | 9.764 | 0.033 | ✓ / ✓ |
| `workspace-scale` | 10.465 | 12.755 | 10.371 | 12.997 | 1.204 | ✓ / ✓ |

**G7c passed 19/19.** Max P99 was 14.383 ms and max P95 over idle was 3.187 ms. Forge P95 was 12.354 ms and P99 was 14.044 ms. Warm choice P95 was 11.954 ms for preview and 27.994 ms for Apply, with 149 observations each. The baseline passed 14/19 with spikes up to 56.009 ms at P99. The baseline missed the frame budget in Forge, three dock streams, live rail, preview and Apply. The warm P11 operations passed. This does not establish a clean paired comparison at the reference size or a causal improvement. All 304 reports across pairs 2–9 were checked against the unrounded limits.

**Host caveat.** With Ikore closed, Windows System (PID 4) thread 26956 accumulated 62.484 seconds of kernel time over 62.789 seconds and 61.188 over 62.206 seconds. That is 99.51% and 98.36% of one of eight logical processors. Both user-time deltas were zero. A second counter reported 97% privileged time. These measurements do not identify the driver or prove a cause for the spikes. At the owner's request the investigation stops here. Keep the timings and thread observations with the delivery. Any post-restart retest is separate. The original thresholds stand.

#### Diagnostic timings only

The G5b evidence bundle retains the raw reports, preflights and diagnostic scripts. The first table pools three sets of 38 intervals inside each 40-frame Forge act per binary. The last two columns show P95 per run in ms. +320 samples the same act in the second cycle. The second table gives three complete Forge versus idle deltas for each size, medians of reported percentiles and counts of passing pairs. Short probes do not replace the full scenarios.

| Act | Base P95 | G7c P95 | Base by run | G7c by run |
|---|---:|---:|---|---|
| board | 18.65 | 14.61 | 15.73 / 15.19 / 19.88 | 16.22 / 14.61 / 15.06 |
| drag | 12.10 | 12.99 | 12.15 / 12.34 / 12.10 | 14.17 / 11.64 / 12.03 |
| drop | 12.47 | 12.79 | 13.42 / 12.47 / 10.92 | 14.71 / 11.21 / 12.73 |
| zoom | 13.15 | 12.54 | 14.82 / 11.87 / 11.49 | 12.77 / 11.89 / 11.44 |
| tasks | 9.40 | 9.82 | 9.69 / 9.13 / 9.40 | 9.87 / 9.23 / 9.91 |
| map | 9.29 | 9.53 | 9.24 / 9.49 / 9.92 | 9.19 / 9.26 / 9.73 |
| journey | 9.42 | 9.37 | 10.02 / 8.75 / 10.05 | 9.98 / 9.43 / 9.27 |
| rupture | 9.06 | 8.78 | 9.18 / 9.26 / 8.97 | 9.37 / 8.72 / 8.79 |
| +320 1280 board | 27.23 | 46.89 | 12.87 / 13.30 / 28.17 | 14.14 / 14.31 / 90.63 |
| +320 1280 drag | 12.91 | 13.12 | 11.39 / 10.99 / 13.86 | 11.28 / 11.65 / 13.94 |
| +320 960 board | 13.23 | 13.05 | 13.34 / 13.24 / 11.82 | 13.05 / 12.01 / 14.19 |
| +320 960 drag | 9.05 | 9.00 | 9.08 / 8.93 / 8.73 | 10.86 / 8.53 / 8.65 |

| Requested | Binary | P95 over idle (3 rounds) | P95 | P99 | CPU P95 | Private MiB P95 | Passed |
|---|---|---|---:|---:|---:|---:|---:|
| 1280x640 | base | 3.401 / 2.993 / 4.376 | 12.741 | 14.213 | 15.831% | 307.0 | 2/3 |
| 1280x640 | g7c | 4.559 / 3.507 / 4.051 | 13.244 | 15.612 | 14.053% | 314.1 | 1/3 |
| 1280x800 | base | 5.073 / 3.428 / 3.766 | 12.822 | 14.979 | 14.141% | 295.5 | 2/3 |
| 1280x800 | g7c | 12.051 / 3.553 / 3.885 | 12.939 | 14.762 | 14.264% | 298.9 | 2/3 |
| 960x640 | base | 1.794 / 1.739 / 3.848 | 11.122 | 13.742 | 12.612% | 241.3 | 3/3 |
| 960x640 | g7c | 5.903 / 2.079 / 10.825 | 15.396 | 18.825 | 14.877% | 230.4 | 1/3 |
| 960x800 | base | 9.016 / 2.197 / 2.189 | 11.338 | 12.973 | 14.120% | 230.5 | 2/3 |
| 960x800 | g7c | 4.295 / 2.086 / 2.283 | 11.466 | 13.014 | 15.433% | 219.0 | 2/3 |
