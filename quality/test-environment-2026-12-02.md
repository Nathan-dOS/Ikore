# Test environment: nextest, tiers and database template (2026-12-02)

Scope: the developer and agent test loop, not product behaviour. Instructions
are in [docs/testing.md](../docs/testing.md#test-environment) and
[AGENTS.md](../AGENTS.md). This file keeps the evidence.

## Environment

- Windows 11 Home 10.0.26300, 8 logical CPUs, NVMe system disk (NTFS,
  Microsoft Defender real-time protection on).
- Rust 1.98.0 (`rust-toolchain.toml`), cargo-nextest 0.9.152 (official prebuilt
  binary).
- Source: `origin/main` `c8416d5` plus this change, in a separate worktree with
  its own `target/`. No other build ran on the machine during the measurements.

## Results

| # | Configuration | Tests | Wall time | Sum of test times | Outcome |
|---|---|---|---|---|---|
| 0 | `cargo test-all` (libtest, 2 threads per binary), gate of 2026-11-26 on `e92603d` | about 2,500 | 4,069 s (67.8 min) | n/a | passed |
| 1 | nextest, default parallelism, no other change | 2,563 | 1,561 s (26.0 min) | 11,731 s | 8 failures (see below) |
| 2 | 1 + database template + lean debug info + rust-lld + `large` group | 2,566 | 792 s (13.2 min) | 4,730 s | 2 failures, 1 flaky (process control) |
| 3 | final configuration, `test-tier.ps1 -Tier full` | 2,566 + doctests | 838 s for nextest + doctests (fmt, boundaries and Clippy warm: 8.5 s) | 4,585 s | passed, 6 flaky |

Run 0 is the Stage 7 timing record of 2026-11-26 on a different commit. It
gives the order of magnitude, not a paired comparison.

Stage 7 gate with this change (`scripts/gate-stage7.ps1 -SkipAdvisories`;
`cargo-audit` was not installed in this worktree): passed in 1,639 s
(27.3 min). The 2026-11-26 gate took 5,039 s (84 min). Steps: nextest 784 s
(2,566 passed, 4 flaky), doctests 9.7 s, cold release build with LTO linked by
`rust-lld` 829 s, Windows smoke 3.2 s, license and source audit 2.1 s.

Tier timings with a warm build (final configuration):

| Selection | fmt + boundaries + Clippy | Tests | Total |
|---|---|---|---|
| `fast`, `-Crates ikore-ui` (ui, app) | 13.7 s | 27.4 s (621 tests) | 41 s |
| `fast`, `-Crates ikore-editor` (editor, ui, app) | 8.6 s | 29.2 s (641 tests) | 38 s |
| `fast`, `-Crates ikore-contracts` (contracts, terminal, core, test-support, ui, app) | 8.9 s | 149.1 s (2,247 tests) | 158 s |
| `fast`, every crate (workspace manifest changed) | 42.0 s (Clippy after a rebuild) | 145.2 s of tests (2,293 tests) | 4.6 min including the rebuild |

Cold build of every test binary (`cargo test --workspace --no-run`):

| Profile | Time | `target/` size |
|---|---|---|
| `debug = true` (former default), MSVC `link.exe` | 1,018 s | 54 GiB (the disk filled during the next build) |
| `debug = "line-tables-only"`, `rust-lld` | 505 s | 20 GiB |

## Where the time went

Run 1 summed 11,731 s across 2,563 tests. 616 tests took 5–15 s each and
accounted for 50% of that time. 496 of them were in `ikore-core`, 334 of those
in `persistence_service`. A test whose only setup is `prepare_service()` took
3.9 s alone on an idle machine. A probe inside `ikore-core` measured:

| Step | Time |
|---|---|
| All 78 migrations, new file, default pragmas | 3.02 s |
| The same with `synchronous=OFF`, `journal_mode=MEMORY` | 1.07 s |
| The same in memory | 1.04 s |
| The same in one transaction (`set_grouped(true)`) | 1.05 s |
| `PersistenceService::initialize`, empty directory | 4.55 s |
| `PersistenceService::initialize`, already migrated file | 0.027 s |

With the template, `ikore-core`'s summed test time went from 5,972 s to
1,217 s. `readiness_report_surfaces_embed_failure_once_model_is_installed`
went from 5.0 s to 0.15 s.

The remaining slow tests are end-to-end by design: whole pulsations through
the CLI fixture binaries, real `git` and `cargo` subprocesses, and multi-version
upgrade fixtures. In run 3, 194 tests of 5 s or more account for 73% of the
summed time.

## Failures under parallel load

None of these failures appeared under the legacy runner's two threads per
binary. All of them pass when run alone (checked twice for the four
process-control tests).

| Cause | Tests seen | Where |
|---|---|---|
| `ResumeThread returned suspend count 2, expected 1` | `git_tool::tests::{commit_plan_*, push_*, pull_ff_only_*, blocking_violations_*, p5_*}`, `custom_pipelines::a_step_the_closing_app_stops_*`, `validation::runner::sanitization_tests::qualified_cargo_*`, `custom_pipeline_tests::host_tool_commit_and_push_*` | `crates/ikore-terminal/src/terminals/process_tree.rs` (`spawn_inner`) |
| Wall-clock budget (50 ms) exceeded in a cold process | `llm::compression::tests::never_compresses_normative_content` | `crates/ikore-core/src/llm/compression.rs` (`preview_compression`) |
| Windows sharing violation (`os error 32`) | `git_tool::tests::saving_rules_versions_hashes_and_deletes_with_project` | test temp directory |
| `database is locked` / timeout under load | `real_pulsation_completes_under_every_view_*`, `pulsation_m5`, `prompt_input_inventory` (killed at the first configuration's 120 s limit, 111–200 s under load) | long pulsation tests |

The configuration answers these with two retries per test, `FLAKY` reporting,
a 5-minute kill limit and at most 4 large tests at a time. The first two rows
are product issues and remain open: process-tree spawn on a loaded machine, and
a budget measured on the real clock. Fixing them needs a product decision.

## Not changed

- The legacy `cargo test-*` aliases and `cargo test-headless` (Docker) still
  run with libtest.
- `scripts/sky-gates.ps1` (Sky branch, not on `main`) still calls
  `cargo test-support` and `cargo test-all`.
- The Cargo validation presets that Ikore offers user projects
  (`docs/cargo-validation.md`) are product behaviour and still use libtest.
- Leftover `.tmp*` directories in `%TEMP%` were counted (2,036, 5.6 GiB), not
  deleted.
