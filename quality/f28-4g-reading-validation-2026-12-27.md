# Feature 28 · 4G · Shell and reading surfaces (12G)

This record covers the two implementation batches for the six v1 profiles. The normal launch still uses v4. Run `scripts/open-visual-demo.ps1 -Scenario demo-4g` for an isolated project with the appearance editor. No provider or production database is needed.

## Shared surfaces

On 2026-12-27 the base was `197bbac`. The release application was built with `cargo build --locked --release -p ikore-app`. The base executable was preserved from `40010a9`, with only documentation changes in between. The Windows display had 2,880 × 1,800 physical pixels at 225%. The client in the latency probes was 1,280 × 779.11 logical pixels.

### Reproductions and checks

- Industrial originally gave a Settings button a 6 px corner instead of 2 px. The regression test now checks all six families in both modes and the shape of the floating sheet. The overlay does not take a place in the layout. The button keeps the same inset by using one pixel of its internal padding on each edge.
- In GPUI, the preview test visits all 432 combinations of profile, theme, motion, size, content and details. The integration test applies six profiles during three replies and three terminal event streams. It checks the live identifiers and counts, selected UTF-8 text, scroll offset, detached chat frame, pipeline zoom and node, and log query.
- The first fast run caught Portuguese in a test string. The new fixture spells *résumé* with combining accents and includes an emoji. The language test and its exemptions were left alone.
- All 72 focused tests passed in strict mode. The fast tier passed 1,202 tests. Affected passed 1,210. The full tier passed 4,723 tests with 34 skipped and 7 doctests. All tiers used four nextest threads. Formatting, crate boundaries, Clippy with warnings denied and the GPUI structure check passed.
- The full run retried eleven tests outside the UI. Seven involved the Windows Git child process returning a suspension count of two. The other failures involved an index becoming ready, project charge state, a simulated CLI timing out before its output limit and the default pipeline charge step. All eleven passed together with retries disabled, without a simultaneous capture. The full run overlapped offline captures, so the slow-test inventory was inspected with `-DryRun` only.
- The eight protected 0A files, `layout_tests.rs` and `agents_canvas/tests.rs` had no diff. `third_party/gpui` had no diff in the initial `581f1cf` batch and later received the explicitly authorized `HVC-GPUI-011` security patch below.

### RustSec and vendored GPUI follow-up (`HVC-GPUI-011`)

PR #127 initially failed only `advisories / Cargo audit (RustSec)` on `RUSTSEC-2026-0724` (`zbus 5.19.0 < 6.9.0`, pulled on Linux/FreeBSD by vendored `gpui`'s `oo7` and `ashpd`). With explicit authorization from Nathan on 2026-12-27 to apply the minimal adjustment in `third_party/gpui` without disabling or ignoring RustSec, patch `HVC-GPUI-011` (allocated as `011` because `HVC-GPUI-010` was already assigned on 2026-11-09 to test-only DPI/layout-node hooks; see `third_party/gpui/IKORE-PATCHES.md` and `quality/stage7-report.md`) updated:

- `third_party/gpui/Cargo.toml`: `oo7` `0.5.0 -> 0.7.3`, `ashpd` `0.11 -> 0.14.3` (`features = ["async-io", "file_chooser", "open_uri", "settings"]`, `default-features = false`), and `http_client` (`gpui_http_client`) `0.2.2 -> 0.3.0` (required because `zbus 6.9.0` pulls `zruntime 0.2.5` and `zocket 0.2.2` requiring `libc >= 0.2.191`, where `libc >= 0.2.190` removed `ENOATTR` on Linux and broke `xattr 0.2.3` via `gpui_http_client 0.2.2 -> zed-async-tar 0.5.0-zed`).
- `third_party/gpui/src/platform/linux/platform.rs`: adapted `ashpd 0.14.3` URI handling (`ashpd::Uri::parse` and `http_client::Url::parse(uri.as_str())` before `to_file_path()`).
- `third_party/gpui/src/app.rs`: removed obsolete `NullHttpClient::type_name` removed in `gpui_http_client 0.3.0`.
- `Cargo.lock`: resolved `zbus 6.9.0`, `libc 0.2.191`, `bitflags 2.13.2`, and `gpui_http_client 0.3.0`, keeping `rustix 1.1.4` and adding zero extra `windows-sys` crates to Windows (27 unused transitive crates removed from the Windows graph).

Revalidation after `HVC-GPUI-011`:

- `cargo-audit v0.23.0` against live RustSec DB `a2b2d223`: `0` vulnerabilities, no ignores.
- Linux compilation on WSL Ubuntu (`rustc 1.98.0`): `cargo check --locked` passed with zero errors or warnings in `gpui` across `-p gpui --lib`, `-p ikore-ui --all-targets`, `-p ikore-app --bins`, and all headless crates.
- `scripts/audit-supply-chain.ps1` (Windows graph): passed across `553` packages (`0` denied, `0` missing, `0` unapproved sources; every added/updated package in `Cargo.lock` is MIT or Apache-2.0 from crates.io).
- `scripts/check-gpui-structure.ps1`, `scripts/check-crate-boundaries.ps1`, `cargo fmt --all -- --check`, `rustfmt --edition 2024 --check` on the modified GPUI files, `cargo check --locked -p ikore-app --no-default-features --bins`, and `cargo test --locked -p ikore-terminal --lib --no-default-features` (`307` passed, `4` ignored) passed.
- `$env:NEXTEST_TEST_THREADS = '4'; .\scripts\test-tier.ps1 -Tier full` passed (`fmt`, boundaries, Clippy `-D warnings`, `4,723` tests passed, `34` skipped, `7` doctests). Two external flaky tests (`only_an_accepted_decision_reaches_the_rules_sky_and_the_forge` and `canvas_cli_offer_requires_consent_and_publishes_one_localized_drawing_on_all_backends`) passed `2/2` on sequential rerun in `--profile strict --test-threads 1` (`27.221 s`).
- The eight protected 0A files, `layout_tests.rs`, and `agents_canvas/tests.rs` remained with zero diff.

### Release timing

The benchmark ran offline, with no build, test, screenshot or other measurement in parallel. Both executables used High Contrast, 30 warmup frames, then 370 intervals per scenario or 1,170 in the appearance probes. The table reports GPUI frame callback intervals in milliseconds. The choice column is the P95 from input to the observation after the updated frame.

| Scenario | Base P95 | Base P99 | Candidate P95 | Candidate P99 | Choice P95 |
|---|---:|---:|---:|---:|---:|
| idle | 9.12 | 9.55 | 8.99 | 9.27 | — |
| shell-single-page | 9.24 | 9.62 | 9.22 | 9.84 | — |
| appearance-preview | 10.18 | 11.59 | 10.19 | 12.28 | 12.70 |
| appearance-apply | 12.22 | 14.70 | 11.98 | 14.14 | 25.15 |
| dock-closed | 9.20 | 9.52 | 9.03 | 9.38 | — |
| dock-three-streams | 10.91 | 12.73 | 11.58 | 14.01 | — |

The paired run started at 12:22 UTC−03. Both executables passed all limits including P99 ≤ 16.67 ms and P95 ≤ idle + 4 ms. There were 149 choices in each probe. Earlier runs failed the idle check, then shell and Apply. At 11:21 both the reference and candidate missed the shell limit at 17.25 and 18.26 ms P99. The reference also failed Apply and the dock. Those attempts are retained alongside the repeat in `target/stage6/12g`. No threshold, scenario code or application binary changed between these runs.

### Native captures

Use `scripts/capture-ui-visual.ps1` and compare the pixels with the reported state. A short scenario name such as `demo-4b` reports `4b-overview` as the rendered scene. The driver records both names. An early pilot revealed that a ready signal can precede the presentation of a floating sheet. When a modal is expected, a print showing the unshaded rail is rejected. Verify other sheets directly at their expected positions. QA scale changes affect the disposable client window only. The operating system keeps drawing its frame at the physical monitor scale.

## Reading surfaces (`feat/f28-camada-4-g5`)

The second batch applies the six v1 profiles across Home, Forge, Pipelines, cards, decisions (`needs_you`, `checkpoint_review`, `component_tree`), Notes, and Companion. Branch `feat/f28-camada-4-g5` synced cleanly with merged PR #127 (`c7acfa5`, including `Cargo.lock` and `HVC-GPUI-011`) via merge commit `a6ae274`. The normal launch remains on v4 until 12H; profiles remain gated behind `demo-4g` and QA scenarios.

### Review fixes and visual regression checks

- **Eight initial-pass findings fixed with failing-first tests**:
  1. Unselected Pipelines agent-block jump buttons (`pipelines_v4/blocks.rs`) stay `.invisible()` until group hover so invisible targets above unselected blocks cannot intercept pointer clicks (`appearance_unselected_block_jumps_do_not_capture_ghost_clicks`).
  2. Active Pipelines run edges (`pipelines_v4/canvas_view.rs::edge_stroke`) keep full `1.0` opacity in all six profiles (maintaining ≥ 3:1 edge-over-canvas contrast) while distinguishing traversed vs. pending stages by stroke width (`(2.4 * scale).clamp(1.6, 2.8)` vs. `(1.05 * scale).clamp(1.0, 1.25)`), while v4 keeps its `1.0` / `0.55` opacity distinction.
  3. Settings segments (`widgets::segment_in_rem`, `widgets::ringed_in_rem`, `settings_modal::ringed`) use `REM = 15.0` so the 2 px keyboard focus ring deducts exactly 2 px from horizontal padding with zero width shift (`appearance_settings_segments_keep_exact_width_when_keyboard_focused`).
  4. In 2 px outline profiles (Industrial and High Contrast), already-selected controls whose resting border equals the accent focus color switch keyboard `focus_visible` to `theme::text()` via `appearance::geometry::focus_ring_color`.
  5. Status-bar decision and console segments (`shell.rs`) replace opacity hover with `surface_hover()`, add keyboard focus rings, and use `theme::attention_badge()` (`(words(needs()), needs_soft())` in profiles; `(on_accent(), needs())` in v4) so text and counters exceed WCAG AA contrast in all profiles and modes.
  6. `appearance::geometry::reveal_action` preserves the configured resting opacity (`revealed_opacity`), keeping disabled controls such as the Forge limit-12 `+` button dimmed instead of forcing `opacity(1.0)`.
  7. `Surface::control_insets` supports asymmetric left/right padding so the minimized Companion launcher (`companion_dock_view.rs`) retains its `12 px / 8 px` inset in v4 and all six profiles.
  8. Archived Notes cards (`notes_v4/card.rs`) keep full `1.0` opacity in profiles and differentiate visually via `theme::bg()`, dashed `border_strong()`, and `inner_edge` style preservation (v4 preserves `0.7` opacity).
- **Clean-context review findings resolved prior to release build**:
  - Companion reply action strip (`companion_reading.rs`) applies its raised surface background only on group hover in profiles, eliminating an empty resting box.
  - Archived Companion rows (`companion_list.rs`) and declined Forge plan cards (`forge_v4/plan.rs`, `forge_v4/view.rs`) use full-opacity `bg()` + dashed border surfaces in profiles instead of dimmed opacity.
  - Removed static `.frame()` / `.control_edge(None)` overlays placed before dynamic borders across ten interactive control sites (`notes_v4`, `forge_v4`, `pipelines_v4`, `checkpoint_review`, `companion_dock_view`, `companion_forge`) in favor of padding-compensated borders and distinct focus rings.
  - Enforced `theme::words(...)` on terminal warning text (`pipelines_v4/terminals_tab.rs`), `context_rail.rs` health cards, and `widgets::badge`, and added `widgets::stepper_current_colors` (`(warning_soft(), words(warning()))` in profiles) to eliminate low-contrast `on_accent` over `warning` (`appearance_stepper_and_declined_surfaces_keep_readable_contrast`).
  - Added profile corners, frame, and top divider to `#context-rail`, symmetric top/bottom dividers on Forge rupture headers, and `accent_soft()` + `theme::strong()` + 2 px focus rings on selected Forge controls.
- **Visual QA defect caught and fixed**: Round 1 inspection caught `+ New conversation` clipping 4–6 px on the right edge of `companion-list` (`LIST_WIDTH = 296.0`) in Ikore Default (Space Grotesk) and Modern (Geist). Replaced the spacer with a wrapping `justify_between()` header row preserving `LIST_WIDTH = 296.0`, locked by `appearance_new_conversation_button_stays_inside_column_in_all_profiles`.

### Test gates (post-final-fix)

- Focused strict appearance suite (`cargo nextest run --locked -p ikore-ui --profile strict -E 'test(appearance)'`): **77 / 77 passed** (`46.051 s`).
- Fast tier (`test-tier.ps1 -Tier fast`): **1,219 / 1,219 passed** (`0` failures).
- Affected tier (`test-tier.ps1 -Tier affected`): **1,227 / 1,227 passed** + **7 / 7 doctests**.
- Full tier (`$env:NEXTEST_TEST_THREADS = '4'; .\scripts\test-tier.ps1 -Tier full`, log `target/test-tier/20261228-011512-full.json`):
  - `fmt` (`12.902 s`), `crate boundaries` (`0.608 s`), `clippy -D warnings` (`15.779 s`), `scripts/check-gpui-structure.ps1`: **passed**.
  - `nextest (default)`: **4,741 / 4,741 passed** (`34` skipped, `0` failed, `1,934.404 s`), plus **7 / 7 doctests** (`85.177 s`).
  - Six external Windows host tests retried once under 4-thread load (`git_tool::tests::pipeline_commit_requires_developer_branch_switch`, `persistence_service::custom_pipeline_tests::host_tool_commit_and_push_pipeline_runs_in_automation_lane_and_links_git_operation`, `sky_host::human_edit_watcher::tests::head_seeding_enables_second_failure_auto_revert_revert_after_commit_and_skips_invalid_head_star`, `canvas_cli_offer_requires_consent_and_publishes_one_localized_drawing_on_all_backends`, `claude_sonnet_generation_rejects_haiku_output_and_terminates_the_process_tree`, `a_cli_that_fails_validation_leaves_only_switching_provider_or_aborting`); zero flaky tests in `ikore-ui`. All six passed **6 / 6** sequentially with `--profile strict --test-threads 1` (`82.117 s`).
- Protected files diff vs. `origin/feat/f28-camada-4`: **0 changes** across the eight 0A files, `layout_tests.rs`, `agents_canvas/tests.rs`, and `third_party/gpui`.

### Visual QA (two rounds) and isolated `demo-4g` proof

- Release binary (`cargo build --locked --release -p ikore-app`, `1,168.5 s`): `86,565,888` bytes, SHA-256 `83E294EADCDD7596DF476C7717CB00B445BAD22275EBBAA33C00358217106C51`.
- **Round 1 (`readingOne` + `readingFix` → `readingFinal`)**: 27 reading/edge scenarios × 6 profiles × 4 quadrants (`dark-normal`, `dark-reduced`, `light-normal`, `light-reduced`) at `1280×800` (`1.5×` QA scale) = **648 PNGs** (`0` audit flags), plus **48 recaptured PNGs** (`4e-tab`, `4e-away`) confirming the Companion header wrap fix (`readingFinal.csv`: `648` rows, `0` flags; `readingFinal-vs-motion.csv`: `324` pairs, median diff `0.0064%`).
- **Round 2 (`readingTwo`)**: 8 core scenarios (`4d5a-queue`, `4d5b-board`, `4b-overview`, `4b-inside`, `4c-needs`, `4c-review`, `demo-4d6`, `4e-tab`) × 6 profiles × 4 quadrants (`192` PNGs) + 19 edge scenarios (`4d5a-calm`, `4d5a-large`, `4d5b-large`, `4d5b-rupture`, `4d5b-plan`, `4b-empty`, `4b-agent-editor`, `4c-needs-empty`, `4c-review-large`, `4c-components`, `4d6-empty`, `4d6-failed`, `4d6-archived`, `4d6-large`, `4d6-page`, `4d6-no-panel`, `4e-float`, `4e-minimized`, `4e-away`) × 6 profiles × 2 normal quadrants (`228` PNGs) = **420 PNGs** (`0` flags; **1,068 PNGs** across Rounds 1 and 2 plus 48 recapture PNGs).
- Cross-round stability (`readingTwo-vs-readingFinal.csv`): `420` pairs, `341/420` < `1.0%`, median client-area diff `0.0263%`, max `8.2386%` (visually verified as live demo clock/relative-time rollover, spinner/pulse animation phase, and native Windows caption focus tint). Side-by-side inspection against the v4 prototypes (`Home`, `Forge`, `Pipelines`, `Notes`, `Companion`) confirmed clean two-line review titles in Default/Modern without encroaching on the summary, clear stroke-width edge progress at full opacity on Pipelines, full-opacity dashed archived/refused surfaces, and zero clipped headers.
- **Isolated `demo-4g` live flow**: Executed the release binary on a disposable `IKORE_DATA_DIR` (`target/visual-demo/12g-e2e-proof/ikore.db`) with zero profile overrides. Verified draft preview (`Modern` + `Light`, `0` DB writes), `Apply` persistence (`ui.appearance = {"schemaVersion":1,"profileId":"modern","profileVersion":1,"mode":"light"}`), immediate repaint across Settings, Home, Forge, Pipelines, Companion, and Notes, and intact `Modern · Light` restoration after closing and reopening the release executable on the same directory.

### Release timing (paired 13-scenario suite)

Run on an idle machine on 2026-12-27 (started `23:53:07 UTC−03`), comparing the preserved base executable (`target/visual-qa/12G/base.exe`, SHA-256 `0016A87DBFC4A62C71555226BBC32397D85F0F6B7EDFDDD87E26D9FE4C8F9094`) against the final second-batch release executable (`g5-final.exe`, SHA-256 `83E294EADCDD7596DF476C7717CB00B445BAD22275EBBAA33C00358217106C51`). Both used `High Contrast`, `1280×800`, 30 warmup frames, and 400 samples (`1,200` for `appearance-*`). Raw JSON reports are preserved in `target/stage6/12g/base-g5/` and `target/stage6/12g/g5-final/`.

| Scenario | Base P95 (ms) | Base P99 (ms) | Candidate P95 (ms) | Candidate P99 (ms) | Candidate Choice P95 (ms) | Verdict |
|---|---:|---:|---:|---:|---:|---|
| `idle` | 9.25 | 9.70 | 9.48 | 9.73 | — | PASS |
| `shell-single-page` | 9.33 | 11.22 | 9.08 | 11.50 | — | PASS |
| `home-scale` | 9.40 | 10.81 | 9.57 | 10.21 | — | PASS |
| `forge-scale` | 12.60 | 14.17 | 12.62 | 14.10 | — | PASS |
| `pipelines-v4-scale` | 9.22 | 9.74 | 9.55 | 9.81 | — | PASS |
| `review-large-diff` | 9.92 | 10.64 | 9.82 | 10.93 | — | PASS |
| `notes-scale` | 9.33 | 9.76 | 9.17 | 9.67 | — | PASS |
| `companion-scale` | 11.08 | 12.44 | 10.10 | 11.41 | — | PASS |
| `dock-closed` | 9.02 | 9.50 | 9.28 | 9.63 | — | PASS |
| `dock-three-streams` | 10.11 | 14.70 | 9.84 | 11.29 | — | PASS |
| `agents-canvas-physics` | 9.65 | 10.00 | 9.67 | 9.90 | — | PASS |
| `appearance-preview` | 9.75 | 11.50 | 10.20 | 12.30 | 13.69 (`149` choices, ≤ 100 ms) | PASS |
| `appearance-apply` | 12.11 | 13.98 | 12.05 | 14.28 | 29.33 (`148` choices, ≤ 250 ms) | PASS |

All 13 scenarios passed **ADR-039** (`P99 ≤ 16.67 ms`, `P95 ≤ idle + 4.00 ms`) and **P11** (`appearance-preview` choice `P95 = 13.69 ms ≤ 100 ms`, `appearance-apply` choice `P95 = 29.33 ms ≤ 250 ms`) on the first paired idle run (`13/13` base, `13/13` candidate, `fixtureReady = true` throughout).
