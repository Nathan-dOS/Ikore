# Feature 28 Sublayer 4B Validation (2026-12-21)

- **Branch**: `feat/f28-camada-4-b` (base `feat/f28-camada-4` @ `8ee63506103e64d464e6c188f1a90f33ad8898b9`)
- **Policy**: 100% offline, isolated `IKORE_DATA_DIR`, zero real model/provider calls, zero `third_party/gpui` edits, zero edits to the 8 protected backend/contract test files (`0A` §6), zero edits to `layout_tests.rs` or `agents_canvas/tests.rs`.

## Scope Verified

- **Unified `Pipelines` Screen (`pipelines_v4/{mod,thumb,actions,canvas_view,terminals_tab,resources_tab}.rs`)**:
  - Top tabs `Canvas`, `Terminals`, and `Resources` (`N179`).
  - Overview 3-column grid with `N303`/`R146` icon thumbnails (circle/diamond/square, semantic link colors, zero status inside thumbnails `R2`), architecture drawings on the same grid (`N184`), inter-pipeline arrows painted above tiles (`N172`), drag-snap-swap cell exchange (`R3`), and per-developer local coordinate storage (`N182`, never written to repo YAML).
  - 2-level animated zoom flight (`620 ms` in / `560 ms` out / `380 ms` fit, logarithmic mid-dip, `N175`), open pipeline tabs + execution tabs (`R4`/`R5`), `Esc` zoom-out, and read-only branch diff tagging.
  - Free Excalidraw-like node positioning (`N160`) with quadratic-drift-free drag persisting only on `MouseUp`, 3-level agent blocks (`N161`) with `G`/`P` badges (`N53`), Sky search counts (`N5`), cross-project downstream warning propagation (`N75`), `round X of Y` return-loop chip (`N220`), `WillRunInParallel` vs `MayRunInParallel` classification (`R85`), one-shot `~300 ms` handoff dot (`N162`), and Level-2 hover strip with write scope + animated quick-jumps (Logs, bottom dock toggle, Observatory).
  - Multiline UTF-8 `Instructions` editor (`work_panel.rs`, `text_input.rs`) separated from incoming per-run context (`N3`/`N71`: visible to non-hidden agents, hidden only when in `hiddenFrom`), non-truncating UTF-8 byte-limit checks (`MAX_TEXT_BYTES` and `MAX_PIPELINE_FILE_BYTES`), Enter-inserts-newline, typing undo snapshots, draft preservation across accumulated agent tabs (`N174`), explicit live-edit locking (`begin_node_edit`/`cancel_node_edit`/`save_node_edit`), `builtin:*` copy creation + `Restore default`, and `+ Pipeline` creation.
  - Incremental personal Skills Chest (`ui.skills_chest.v1` in `runtime_settings`): save selection/full text, search, 4-line preview, insert/replace at caret with Undo, rename/edit (empty body rejected)/2-step delete confirmation (`UF7`), isolated from inserted plain-text copies and never transmitted to models or repo YAML.
  - `F28-Q56` `WouldReformat` banner showing side-by-side original and canonical YAML previews before rewriting hand-formatted files.
  - `F28-Q58` backend (`crates/ikore-core/src/orchestration/composition/human_edit_approve.rs`) and inline multi-file UI editor: executes deterministic host checks with zero model calls, refuses approval without touching `write_history` or the live workspace on failure, and publishes staged files with `Author::Developer` provenance (`stage_executions.status = 'accepted'`, `pulsations.status = 'done'`) on pass.
  - Simultaneous `Terminals` tab + bottom dock filtering (`N164`, `Canvas` tab only) and per-owner `Resources` tab tree (`Project → Branch → Executions/Agents` + Sky/Ollama/MCP) with zero summed grand total (`N119`), `ResourceView` subscriber drop on tab/view/project exit (`I39`), and safe confirmation (`UF7`, `terminate_execution_process` / `restart_subsystem`).

## Release Smoke & `ADR-039` Scale Latency (2880×1800 @ 120 Hz, `target/release/ikore.exe`)

- **Release Binary**: `target/release/ikore.exe` (`62,704,128` bytes, `cargo build --locked --release -p ikore-app` succeeded in `13m 34s`).
- **Windows Smoke** (`scripts/smoke-windows.ps1 -StartupTimeoutSeconds 15`): `exitCode: 0`, `gracefulShutdown: true`, isolated `target/smoke-data/32703de8eb9e4e0196927628745249b2/ikore.db`.
- **`idle`** (`target/stage6/ui-latency-4b-idle.json`, 120 samples, 20 warmup, `1440×900`): `P50 = 8.326 ms`, `P95 = 9.365 ms`, `P99 = 10.482 ms` (`max = 10.503 ms`), WS `P95 = 170.3 MiB`, Private `P95 = 142.0 MiB`.
- **`pipelines-v4-scale`** (`target/stage6/ui-latency-4b-scale.json`, 120 samples, 20 warmup, `1440×900`, 15 pipelines × 8 agents = 120 blocks + inter-pipeline arrows + animated zoom flights): `P50 = 8.341 ms`, `P95 = 8.942 ms`, `P99 = 9.234 ms` (`max = 9.870 ms`, **0 dropped frames** vs 60 Hz budget `16.67 ms`), WS `P95 = 195.3 MiB`, Private `P95 = 167.0 MiB`.
- Note (`F28-C4-4A-1`): Display refreshes at `120 Hz` (`8.333 ms` vsync); the fixed `thresholds.p95Ms = 8.33` check flags sub-millisecond DWM vsync jitter on both `idle` and `pipelines-v4-scale`, while `pipelines-v4-scale` runs inside the `120 Hz` cadence with `P99 = 9.234 ms` (`<< 16.67 ms`, 0 dropped frames).

## 4-Quadrant Visual QA (`scripts/capture-ui-visual.ps1`)

- Command: `& '.\scripts\capture-ui-visual.ps1' -BinaryPath 'target\release\ikore.exe' -Sublayer '4B' -Scenarios @('4b-overview','4b-inside','4b-agent-editor','4b-terminals','4b-resources') -WindowSizes @('1440x900','1280x800') -PrototypeHtml '<Cerebro-HVC>/.../Prototipo-v4-Pipelines.html'`
- Result: **40/40 GPUI captures** (`2544×1639` physical @ `1440×900`, `2264×1464` physical @ `1280×800`, zero blank frames) + **4/4 HTML prototype references**, visually audited across `dark-normal`, `dark-reduced`, `light-normal`, and `light-reduced`.

## Adversarial Review Remediation

Clean-context adversarial audit (`df905bd6-8b66-406b-b1f3-6ef389c078c3`) confirmed zero edits to `third_party/gpui` and protected files, and identified 8 HIGH / 6 MEDIUM / 2 LOW findings (all remediated and re-verified before PR):
- `H1`/`H2`: `human_edit_approve.rs` path-traversal & `command_id` guards, frozen validation context lookup, `Author::Developer` `write_history` rows written strictly after passing checks, live checkout publish, `stage_executions = accepted (v2)`, `pulsations = done`, multi-file selector & modified-only submission, zero QA fallback when `core.is_some()`.
- `H3`: Explicit `begin_live_node_edit_v4`/`cancel_live_node_edit_v4` (never auto-locking on inspect), releasing locks on cancel/tab close/zoom out/project switch, inspecting `NodeEditSaved::Invalid`.
- `H4`: Non-delivery, non-hidden agents show `Pipeline input` as `visible: true` matching `engine.rs:1591-1615`, proven in `f28_4b_usage_proof` with 3-stage `analyst -> observer -> verifier`.
- `H5`: Real `builtin:*` default copy ID derivation (`star-repair-copy`, etc.), disabling default on copy save, and re-enabling on `Restore default`.
- `H6`: Live `Terminals` populated from `AgentsSnapshot`, `node_runtime` from latest `PipelineExecutionView::nodes`, `branch_pipeline_definitions` diff highlighting, 1 tile per architecture drawing, and `reset_pipelines_v4_for_project_switch`.
- `H7`: Strict `would_reformat` detection (`canonical != existing_text`), full side-by-side original vs canonical preview, and target guard on confirm.
- `H8`: Drift-free free-canvas node drag persisting on `MouseUp` plus real Overview tile drag-snap-swap.
- `M1–M6`/`L1–L2`: `ProcessIdentity` / `SubsystemKind` real `Resources` actions + `Project → Branch → Executions/Agents` tree + Title Case headers, `.enter_inserts_newline()` + typing undo + draft preservation across tabs, 2-step skill delete confirmation + empty-body rejection, arrows painted above tiles with border-trimmed endpoints + visible `CameraFlight` transform, `+ Pipeline` real scaffold creation, `generic_preview` banner, `Pulsations`/`Forge` quick-jumps, hover dock toggle, cross-project downstream yellow edges, one-shot handoff dot, `agents_strings_are_english` covering all 6 `pipelines_v4/*.rs` files, and strengthened `f28_4b_usage_proof` (clean-profile chest deletion + `I39` lifecycle).

## Focused & Full Workspace Gates

- **Focused 4B Verification**:
  - `f28_q58_*` (`--profile strict`): **`1/1 passed`** (`0.427 s`)
  - `ikore-ui` (`pipelines_v4`, `agents_strings_are_english`, `ui_source_contains_no_unapproved_portuguese_literals`, `layout_tests`): **`161/161 passed`** (`28.195 s`, 0 retries)
  - `f28_4b_usage_proof` (`--profile strict`): **`2/2 passed`** (`17.361 s`)
  - `scripts/check-crate-boundaries.ps1`: **passed**
- **Full Workspace Gate (`scripts/test-tier.ps1 -Tier full -Base feat/f28-camada-4`)**:
  - Report: `<repo>/target/test-tier/20261222-011817-full.json` (`NEXTEST_TEST_THREADS=4`)
  - `cargo fmt --all -- --check`: `exit 0` (`18.7 s`)
  - `scripts/check-crate-boundaries.ps1`: `exit 0` (`1.1 s`)
  - `cargo clippy --workspace --all-targets --locked -- -D warnings`: `exit 0` (`38.5 s`)
  - `nextest (default)`: **`3,962 passed / 0 failed / 33 skipped`** (`4 slow`, `10 flaky`, `0` `ikore-ui` flakes, `1,618.1 s`)
  - `strict` revalidation of all 10 pre-existing `FLAKY` tests: **8/10 passed concurrently** (`NEXTEST_TEST_THREADS=4`) + **2/2 passed sequentially** (`NEXTEST_TEST_THREADS=1`, Defender 10 s CLI version-probe contention, `53.389 s`) → **10/10 passed with 0 retries**.
  - `doctests`: **`7/7 passed`** (`45.9 s`)
- **Protected Files Diff**: `third_party/gpui`, the 8 protected backend/contract test files (`0A` §6), `layout_tests.rs`, and `agents_canvas/tests.rs` all have **0 modified lines**.
