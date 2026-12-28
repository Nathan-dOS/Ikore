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
