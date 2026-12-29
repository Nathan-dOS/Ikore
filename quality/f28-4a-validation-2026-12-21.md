# Feature 28 Sublayer 4A Validation (2026-12-21)

- **Branch**: `feat/f28-camada-4-a` (base `feat/f28-camada-4` @ `004fa7bd94ac42615946015c6b176a90c3d6df5f`)
- **Policy**: 100% offline, isolated `IKORE_DATA_DIR`, zero real model/provider calls, zero `third_party/gpui` edits, zero edits to the 8 protected backend/contract test files.

## Scope Verified

- Dual Dark/Light theme tokens (`theme.rs`) with live theme switching and `runtime_settings` persistence (`ui.theme_mode`).
- Centralized motion engine (`motion.rs`) honoring both OS accessibility preference and app `Reduced Motion` (`ui.reduced_motion`), with zero idle timers/animation frames when resting.
- Unified Ikore Pulse vector icon set (`24×24`, `1.7` stroke, 91 static SVGs + 542 animated frames across 35 clips) and hover/click vector animations (`animated_icon.rs`).
- Single-page shell (`shell.rs`, `shell_commands.rs`, `command_palette.rs`): `74 px` monochrome nav rail with Y-sliding elevator marker, `Learning` anchor screen (`learning_view.rs`), single unified top breadcrumb line with `"Back to Home"`, read-only branch chip, and `"Show panel"`, `Ctrl+K` Command Palette (`OV12`), `Ctrl+J` Next that needs you (`N180`), `g`+letter chords, centralized `Esc` chain, and `ⓘ` info tips (`N236`).
- Projects → Branches → Executions sidebar (`projects_sidebar.rs`) with strict urgency ordering, 3 s reorder debounce + hover freeze (`UF2`), read-only branch inspection, and cross-project place persistence (`UF8`).
- Single right work panel (`work_panel.rs`, `context_rail.rs`) with `Execution`, `History`, accumulable `Agent` tabs (`N174`), `Files`, `Search`, transient `Diff`, and removal of legacy `Run` tab (`N181`) and `48 px` collapsed strip (`N211`).
- Offline DPI-aware Visual QA driver (`scripts/capture-ui-visual.ps1`) and `ADR-039` `shell-single-page` benchmark (`performance_shell.rs`).

## Release Smoke & `ADR-039` Latency (2880×1800 @ 120 Hz, `target/release/ikore.exe`)

- **Windows Smoke** (`scripts/smoke-windows.ps1`): `exitCode: 0`, `gracefulShutdown: true`, isolated `target/smoke-data/.../ikore.db`.
- **`idle`** (`target/stage6/ui-latency-4a-idle.json`, 120 samples, 20 warmup, `1440×900`): `P50 = 8.337 ms`, `P95 = 8.705 ms`, `P99 = 9.010 ms` (120 Hz vsync period = `8.333 ms`; `+0.37 ms` DWM vsync jitter).
- **`shell-single-page`** (`target/stage6/ui-latency-4a.json`, 120 samples, 20 warmup, `1440×900`, 3 projects / 15 executions + live theme/rail/sidebar/panel/palette transitions): `P50 = 8.344 ms` (`+0.007 ms` vs idle), `P95 = 9.009 ms` (`+0.304 ms` vs idle), `P99 = 9.959 ms` (`+0.949 ms` vs idle, `max = 16.309 ms`, **0 dropped frames** vs 60 Hz budget `16.67 ms`), Working Set `P95 = 180.3 MB`.
- Note (`F28-C4-4A-1`): Because the display refreshes at `120 Hz` (`8.333 ms` vsync), the fixed `thresholds.p95Ms = 8.33` check marks both `idle` (`8.705 ms`) and `shell-single-page` (`9.009 ms`) as `passed: false` due to sub-millisecond DWM vsync jitter rather than UI work; overhead over `idle` is `+0.30 ms` at P95 and `+0.95 ms` at P99.

## 4-Quadrant Visual QA (`scripts/capture-ui-visual.ps1`)

- Command: `& '.\scripts\capture-ui-visual.ps1' -BinaryPath 'target\release\ikore.exe' -Sublayer '4A' -Scenarios @('4a-shell','4a-learning','4a-palette','4a-collapsed','4a-home') -WindowSizes @('1440x900','1280x800') -PrototypeHtml '<Cerebro-HVC>/.../Prototipo-v4-Pipelines.html'`
- Result: **40/40 GPUI captures** (`2544×1639` physical @ `1440×900`, `2264×1464` physical @ `1280×800`) + **4/4 HTML prototype references**, zero blank captures, visually audited across `dark-normal`, `dark-reduced`, `light-normal`, and `light-reduced`.

## Full Workspace Gate (`scripts/test-tier.ps1 -Tier full`)

- Command: `$env:NEXTEST_TEST_THREADS = '4'; & '.\scripts\test-tier.ps1' -Tier full -Base feat/f28-camada-4`
- Report: `<repo>/target/test-tier/20261221-202127-full.json`
- `cargo fmt --all -- --check`: `exit 0` (`8.7 s`)
- `scripts/check-crate-boundaries.ps1`: `exit 0` (`0.5 s`)
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: `exit 0` (`26.1 s`)
- `nextest (default)`: **`3,945 passed / 0 failed / 33 skipped`** (`4 slow`, `3 flaky`, `0` `ikore-ui` flakes)
- `strict` revalidation of all 3 pre-existing `FLAKY` tests (`grace_period_uses_manual_clock_without_sleeps_and_flushes_on_file_switch`, `human_edit_store_saved_on_branch_a_does_not_appear_on_branch_b`, `what_came_between_the_author_and_a_refused_commit_runs_again_before_it`): **`3/3 passed`** (`21.99 s`, 0 retries)
- `doctests`: **`7/7 passed`** (`52.7 s`)
- Protected files diff (`third_party/gpui` + 8 backend/contract test files from `0A` §6): **empty (0 lines)**.
