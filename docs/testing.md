# Testing and validation

Start here. The sections after "Test environment" record the focused
selections and evidence of individual features.

## Test environment

### Test tiers

Tests run with [cargo-nextest](https://nexte.st) 0.9.152 or later, configured in
[.config/nextest.toml](../.config/nextest.toml). Nextest runs every test in its
own process and schedules the tests of all binaries together on every core.
`cargo test` runs one binary after another, two threads each in the legacy
aliases. Install the official prebuilt binary once:

```powershell
curl.exe -LsSf https://get.nexte.st/latest/windows -o "$env:TEMP\nextest.zip"
Expand-Archive "$env:TEMP\nextest.zip" -DestinationPath "$env:USERPROFILE\.cargo\bin" -Force
cargo nextest --version
```

[scripts/test-tier.ps1](../scripts/test-tier.ps1) runs one of three tiers. It
compares the working tree, including untracked files, with the merge-base with
`origin/main` (or `-Base <ref>`). It maps each changed file to its crate and adds
every crate that depends on it through normal, build or dev edges. A change to
`Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `clippy.toml`, `.cargo/`,
`.config/nextest.toml` or `third_party/` selects every crate. Files outside
`crates/` (docs, quality, scripts) select none; fmt, crate boundaries and Clippy
still run.

| Tier | Runs | Use |
|---|---|---|
| `fast` (default) | fmt, crate boundaries, Clippy, nextest profile `fast` on the affected crates | after each edit; the agents' default check |
| `affected` | the same with every test of the affected crates (profile `default`) and the doctests | before committing |
| `full` | fmt, crate boundaries, Clippy, every workspace test and the doctests | before a pull request; after migrations, dependency or toolchain changes |

`-Crates ikore-ui,ikore-editor` replaces the diff with an explicit crate list.
`-ListOnly` prints the selection and the commands. `-TestsOnly` skips fmt,
boundaries and Clippy. Each run writes `target/test-tier/<time>-<tier>.json`
with the head, base, crates and the duration of each step. The Stage 7 gate
(`scripts/gate-stage7.ps1`) runs the same nextest suite and doctests, then the
release build, the smoke test and the audits.

The `fast` profile excludes all test-support integration tests (package
`ikore-test-support`, kind `test`) and a generated list of tests measured at 5
s or more. The list sits between the `BEGIN/END generated slow tests` markers.
After a complete run on an idle machine, regenerate it with
`scripts/update-slow-tests.ps1 [-ThresholdSeconds 5] [-DryRun]`, then commit
the result. An outdated list only makes `fast` slower; it never hides a failure
from `affected` or `full`.

### Ad-hoc runs and filters

`cargo nt` is an alias for `cargo nextest run --locked --workspace`. Narrow it
with a [filterset](https://nexte.st/docs/filtersets):

```powershell
cargo nt -E 'package(ikore-core)'
cargo nt -E 'test(/orchestration::composition::recovery/)'
cargo nt -E 'binary_id(ikore-test-support::cli_executor)'
cargo nt -E 'test(=settings::tests::writes_secret_once_and_clears_input)'
cargo nt --profile strict -E '...'    # no retries, stop at the first failure
cargo nextest list --workspace -E '...'  # confirm a filter selects real tests
```

Keep `--workspace` and filter with `-E`. With `-p <crate>`, Cargo unifies a
different feature set, for example without the `ikore-test-support` features
on `ikore-core`, and recompiles `ikore-core` and its dependents in a second
variant. `scripts/test-tier.ps1` always builds with `--workspace` for this
reason. Nextest does not run doctests; use
`cargo test --locked --workspace --doc`. There are few doctests, so the tiers
always run the workspace set.

Profiles in `.config/nextest.toml`:

| Profile | Retries | Notes |
|---|---|---|
| `default` | 2 | Every test. A test is reported as slow after 60 s and killed after 5 min. JUnit: `target/nextest/default/junit.xml` |
| `fast` | 2 | `default` minus all test-support integration tests and the generated slow list |
| `strict` | 0 | Stops at the first failure; use it to reproduce a `FLAKY` result |

The three integration binaries in `ikore-test-support/tests/` run in the
affected and full tiers. The fast profile excludes all three. Keep their
modules in `main.rs` so Cargo does not link one executable per file.

| Binary | Nextest group | Selection |
|---|---|---|
| `cli_executor` | `cli-executor` (2) | CLI version probes and execution |
| `integration_large` | `large` (4) | Whole pipelines, heavy subprocesses, slow or opt-in tests |
| `integration_fast` | Default pool | Short local tests without heavy processes |

Select a module with `cargo nt -E 'binary_id(ikore-test-support::integration_fast) & test(/^canvas::/)'`.
Check module selection with `cargo nextest list --locked --workspace --run-ignored all`
before changing a group. When a test launches its own binary, pass the
full module path to libtest's `--exact`. Run `isolated_home_and_hooks` and
`formatter_all_or_none` to verify the child effects. A successful process
exit alone can mean that zero tests matched. Compare the binary, module path, test name and
ignore flag. Use list mode only for live tests unless separately authorized.

### Measurements (2026-12-02)

Measured on Windows 11 with 8 logical CPUs, at `origin/main` `c8416d5` plus this
change. [quality/test-environment-2026-12-02.md](../quality/test-environment-2026-12-02.md)
has the method and the raw numbers.

| Run | Wall time |
|---|---|
| `cargo test-all` (libtest, gate of 2026-11-26) | 67.8 min |
| nextest, before the database template and build profile | 26.0 min |
| nextest, final configuration (`full` tier: nextest and doctests) | 14.0 min |
| `fast` tier, only `ikore-ui` changed | 41 s (25 s of tests) |
| `fast` tier, `ikore-contracts` changed (core, terminal, test-support, UI) | 2.6 min |
| Cold build of every test binary | 17.0 min, 54 GiB → 8.4 min, 20 GiB |

### Database template

`PersistenceService::initialize` on an empty directory runs every migration:
about 4.5 s, about 3 s of it in fsyncs. On an already migrated file it takes
about 30 ms. Hundreds of tests start from an empty data directory. In test
builds, [crates/ikore-core/src/test_db_template.rs](../crates/ikore-core/src/test_db_template.rs)
therefore copies a migrated template to the new `ikore.db` before
`initialize` opens it. The template is created with the same migration step
`initialize` performs (foreign keys off), once per migration set, at
`target/<profile>/ikore-test-db-template/<key>.sqlite`. The key hashes every
embedded migration's version, name and checksum plus the SQLite version, so
adding or editing a migration builds a new template. `cargo clean` removes it.

After a successful publish, the test harness prunes only its own
`target/{debug,release}/ikore-test-db-template` directory. It keeps the
published key and the newest other template with their WAL and SHM files.
Other recognized files, including abandoned PID/UUID builds, are eligible
only after ten minutes. Missing metadata, future timestamps and sharing
violations must not prevent seeding. A cache hit does no scanning.

Run `cargo nt --profile strict -E 'test(test_db_template::tests::)'` for
the controlled timestamp boundary, missing and foreign directories, many
recent keys, abandoned builds, sidecars and read-only orphan tests. On
Windows an exclusive handle forces a deletion failure during publication.
Check the copy and migration history as well as the existing database
and service initialization tests. No test waits for a file to expire.

- `initialize` then follows its ordinary path (checksum reconciliation, the
  foreign-key check, project-deletion recovery, legacy adaptation, built-in
  templates) with the test's own clock and dependencies. No migration is pending.
- It never replaces an existing file. Tests that prepare a V1–V13 or legacy
  database first, such as `serial_upgrade` and the pre-V24 backup tests, keep
  exercising the real upgrade path.
- Any failure, for example a race between two first runs, falls back to running
  the migrations.
- `IKORE_TEST_DB_TEMPLATE=off` disables the copy for a diagnosis run.
- The code compiles only under `cfg(test)` or the `ikore-core` feature
  `test-db-template`, which only the `[dev-dependencies]` of
  `ikore-test-support` and `ikore-ui` enable. Resolver 3 does not unify
  dev-dependency features into `cargo build`/`cargo run`. The crate boundary
  check fails if a normal dependency or a feature enables it.
- `test_db_template::tests` compares the seeded schema and migration history
  with a freshly migrated file.

### Build profile

`[profile.dev] debug = "line-tables-only"` keeps file and line numbers in
backtraces, without variable information. Each of the about 70 test binaries
links its own PDB, and with full debug information the test `target/` reached
54 GiB and filled the disk. For a debugger session, build with
`$env:CARGO_PROFILE_DEV_DEBUG = 'true'`.

`.cargo/config.toml` links `x86_64-pc-windows-msvc` with `rust-lld.exe`, the
LLVM linker shipped with the Rust toolchain (`lib/rustlib/<host>/bin`; rustc
finds it without `PATH`). Delete the `[target.x86_64-pc-windows-msvc]` block
to return to MSVC `link.exe`. The two changes together halved the cold build
of the test binaries; the release build keeps its own profile (LTO).

### Flaky tests

A test that fails and then passes on a retry is printed as `FLAKY` and marked
in JUnit (`flakyFailure`). It is a signal, not a pass. Reproduce it with
`cargo nt --profile strict -E 'test(=<name>)'`, alone and under load. Known
causes on 2026-12-02, open for a product decision:

- **Process-tree control under load.** `ikore-terminal`
  `terminals/process_tree.rs` requires `ResumeThread` to return a previous
  suspend count of exactly 1. Under heavy parallel load it sometimes returns 2,
  meaning another party suspended the new process's thread as well. The spawn
  then fails with `ResumeThread returned suspend count 2, expected 1`. This was
  seen in `git_tool::tests::*`, `validation::runner::sanitization_tests::qualified_cargo_*`
  and `custom_pipelines` tests. Alone they pass. The same failure can reach a
  user on a busy machine.
- **Wall-clock budget.** `llm::compression::preview_compression` compares
  `Instant::elapsed()` with a 50 ms budget. In a fresh test process the first
  regex compilation sometimes exceeds it, so
  `never_compresses_normative_content` sees `timeout_fail_open`.
- **Shared resources under load.** Windows sharing violations (`os error 32`)
  in `git_tool` tests and `database is locked` in long pulsation tests.
- **CLI version probe under load (decided).** Each `ikore-test-support`
  `cli_executor` test copies `cli_fixture.exe` to new `.exe` files in `%TEMP%`,
  and the CLI runtime probes each one with `--version` under the fixed 10 s
  limit (`CLI_VERSION_PROBE_TIMEOUT` in `ikore-terminal` `terminals.rs`). With
  8 threads and Windows Defender scanning every new executable, the probe ran
  out of time in 9 of these tests during the Sky layer 4.0 gate (2026-12-02).
  The symptoms are `Process("The version check took longer than 10 seconds.")`,
  `cli_timeout`, `cli_process_failed` and `Elapsed(())`. With
  `--test-threads 4` the same run passed. Nathan decided on 2026-12-02 that the
  product's 10 s limit does not change. Instead, `.config/nextest.toml` puts the
  `cli_executor` binary in its own `cli-executor` test group (at most 2 at a
  time), outside the `large` group. The two groups are separate limits, so up
  to 6 heavy tests run together (4 `large` + 2 `cli-executor`), also by
  Nathan's decision of 2026-12-02. The cap reduces these timeouts but does not
  remove them. In a full run on an idle machine (2026-12-02, 686 s), no
  `cli_executor` test failed after its retries, but 5 were `FLAKY`, and 4 of
  those hit the 10 s version check or `cli_timeout` on the first try. If it
  returns, check the Defender load before touching the limit.
  `Elapsed(())` can also come from the test's own wait for a run to finish,
  which is not a product limit. It was 5 s and ran out on CI on 2026-12-23
  (`official_adapters_capture_and_resume_the_exact_native_session`), so
  `STATUS_WAIT` in `cli_executor.rs` is now 30 s.
- **First read of the Cargo tools on CI.** Before a qualified Cargo check, the
  app hashes `cargo`, `rustc` and `rustdoc` under a 10 s limit. That takes about
  1 s in a debug build, but on 2026-12-23 the first read stalled on CI and
  `qualified_cargo_executes_a_real_offline_workspace_and_rejects_missing_preparation`
  failed with `Inspecting the installed Cargo toolchain exceeded 10 seconds.`
  The app keeps 10 s; the `ikore-core` unit tests now wait 60 s
  (`TOOLCHAIN_INSPECTION_LIMIT` in `validation/profile.rs`).
- **Not yet investigated.** `ikore-terminal`
  `quota::meter_tests::run_boundaries_attribute_the_change_and_flag_overlaps`
  was `FLAKY` once in the same idle run (assertion at `meter_tests.rs:556`). Its
  cause is unknown.

### Temporary files

Tests create their directories with `tempfile` in `%TEMP%`. A test that is
killed, or a `TempDir` whose removal fails because of a Windows file lock,
leaves its `.tmp*` directory behind. On 2026-12-02 there were 2,036 of them,
5.6 GiB in total; on 2026-12-21, about 94,000 (250 GB).

The lock is almost always an open SQLite database, and a full run on 2026-12-22
had 943 such tests (4.4 GiB). Two things keep it open:

- **Field order in a fixture.** Rust drops struct fields in declaration order, so
  declare `TempDir` fields after everything that reads or writes inside them.
- **The host's Sky registry.** Opening a project stores a `SkyApp`, with a clone
  of the service, in a process-wide map (`sky_host::app`). That is right for the
  app and keeps the database open until the test process exits.

So every run gets its own folder, `%TEMP%\ikore-tests\<run>`, removed after the
test processes have ended:

- A direct `cargo nextest run` (any profile) does it through the setup script in
  `.config/nextest.toml`. `scripts/nextest-temp.ps1` starts a hidden process that
  waits for nextest to exit and then removes the folder.
- `scripts/test-tier.ps1` and `scripts/gate-stage7.ps1` do it themselves and also
  report what was left.

Set `IKORE_KEEP_TEST_TEMP=1` to keep the folder for a diagnosis. `cargo test`
(and the `cargo test-*` aliases) still writes to `%TEMP%` directly; those
directories are safe to delete when no test is running.

## Sky agent mechanisms

Slice 4f marks `CO-R16`, `E10`, `SS-R17`, and `ST-R03` green in
`scripts/sky-gates.ps1 -Set quick -GreenSlices '4.0,4a,4b,4c,4d,4e,4f'`.
The frozen suite stays at `148fceb1e8ec1a98d29d6e753674fda5abc6b83e`.
Ordinary tests cover event batching with duplicate and successive transitions,
omitted no-op transitions, deterministic ordering, empty batches, and an initial
feature package that preserves document order and leaves an already-used budget intact.
Grant tests cover byte-for-byte serialization of stored definitions without `sky`,
validation codes and bounds, inheritance and clearing of a parent grant, and the
seven role presets. Core tests cover transport enum names in both directions, exact
authorization by operation and kind, and removal of feature search without an active feature.
Event persistence tests use SQLite and a local Observatory fixture. They cover
the V81-to-V82 upgrade with existing data, two Stars batched in one publication,
idempotent reindexing, and project opening after a crash before the previous
generation is pruned.
Feature package tests use the real Forge source link and Observatory bootstrap.
They cover the twelve-Star cap, document order, quarantine exclusion, unchanged
query budget, and the tool-output projection without fingerprints or source code.
A step without a single linked feature retains its other grants.
Lifecycle tests exercise the pulsation and automation recovery paths. They cover
pause and resume with a new token, publication after acceptance, cancellation
with discarded proposals, recovery of durable query debits after an unpaused
crash, and independent budgets for parallel work units. CLI fixtures cover
MCP, Path C and an adapter without resume. A scripted API route verifies that
its provider request receives no tools. The automation and pulsation tests
verify the Observatory read block. Standard tests never use a real CLI or Ollama.
Tool listing tests validate the examples against the announced JSON Schema
and remove each required field in turn. Restricted grants test search and
proposal variants and check the stored kinds and types described for write tools.
HTTP clients built through `ikore_terminal::http_client` (re-exported by
`ikore_core::http_client`) and the leaf `ikore-voice` artifact downloader always
bypass environment proxies for loopback hosts (`127.0.0.0/8`, `::1`,
`::ffff:127.0.0.0/104`, `localhost`), while retaining `HTTP_PROXY`/`HTTPS_PROXY`/
`ALL_PROXY` and user `NO_PROXY` entries for external hosts (`4-Q87`). The full test suite passes with `HTTP_PROXY`/`HTTPS_PROXY` (or lowercase
`http_proxy`/`https_proxy`) set and without `NO_PROXY`.

Slice 4i completes Sky Layer 4 (`4.0,4a,4b,4c,4d,4e,4f,4g,4h,4i`): all 117
contract/scale `sky-red` tests were promoted into the default workspace test
suite via approved marker change `4-T10` (`// sky-red:<slice>:<id>`, commit
`aa74df498a0a6fe67df91129745203e536c57003`, recorded as `frozenBase` in
`scripts/sky-red-todo-baseline.json`). `scripts/sky-red.ps1` recognizes both
`#[ignore = "sky-red:..."]` and `// sky-red:...` markers and executes with
`-- --include-ignored` filtered by `sky_red` so unrelated ignored tests remain
excluded. Legacy knowledge code, 16 legacy-only SQLite tables and 11 retired
`runtime_settings` keys were removed in forward-only migration `V85` (covered by
`serial_upgrade::v84_to_v85_*`). The `ikore-core` `bench-hooks` feature was
removed; `ikore-test-support --features sky-baseline` retains the Sky benchmark
phases (`sky-search`, `e7`, `sqlite`), while the legacy baseline harness remains
pinned on the annotated tag `sky-legacy-baseline`. Closing `full` suite totals
at `4e8b7ea` (`NEXTEST_TEST_THREADS=4`, proxy active without `NO_PROXY`):
**2,976 passed** (including all 117 promoted `sky-red` tests; `2,930 - 90 + 19 + 117 = 2,976`),
**31 ignored** (down from 148; 0 ignored tests removed with legacy), **2 doctests**,
**0 failures**, and 2 `FLAKY` `cli_executor` tests (known *CLI version probe under
load* category) that passed alone under `cargo nt --profile strict` (`2.293 s` and `2.378 s`).

### Sky Layer 5 real validation, calibration and S15

Layer 5 validates Sky in release mode against `sky-legacy-baseline` (on
reproducible branch `bench/sky-legacy-paired`) using real local Ollama
(`nomic-embed-text:137m-v1.5-fp16`, digest
`0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f`) and
`WordPieceTokenCounter`. New opt-in benchmark harnesses (outside the default
test tiers, gated behind `ikore-test-support --features sky-baseline`):

- `scripts/sky-layer5-paired.ps1`: Latin-square paired driver interleaving
  `legacy_shadow`, `legacy_off`, `sky_a` (feature/stage + `SS-R17` initial
  package, with `sky_a_search_only` alongside), and `sky_b` (project scope)
  over 5 seeded rounds with question-level 10,000-resample paired bootstrap
  (`seed = 5`).
- `scripts/sky-baseline.ps1` phases: `paired-corpus-diagnosis`,
  `sky-ablations-real`, `sky-degraded-bm25`, `sky-calibrate`, `sky-mutations`,
  `sky-scale`, `sky-scale-100`, `sky-scale-1000`, `sky-scale-10000`, `s15-5000`,
  `s15-50000`, plus `sky-search`, `e7`, and `sqlite`.
- `examples/sky_s15.rs`: full 15-process `cli_fixture` + 15-bridge `ikore-mcp`
  concurrency workload over `SkyTransportHost` (`s15-synthetic` smoke,
  `s15-5000`, `s15-50000` with HNSW).
- `examples/sky_real_repo.rs`: opt-in real-repository qualification and
  `R0' -> HEAD` Git replay driver (`5-Q22`, `5-Q23`; consumes real Claude Code
  `haiku` quota). Below-minimum criteria report `not_exercised` rather than
  `pass` (tested in `ikore-test-support` `sky_bench::layer5`).
- `sky_baseline.exe sky-refusal-curve <out.json>`: opt-in single-pass cached
  Ollama sweep of `absolute_cosine.nomic` (`0.35..=0.70`, step `0.05`) across
  scopes `(a)` and `(b)` without modifying `params.rs` (`5-Q25`).

To repeat the `5-Q23` real-repository qualification on a disposable clone
(requires local Ollama with the pinned digest and authenticated `claude` CLI;
never push from the disposable clone):

```powershell
git clone https://github.com/Nathan-dOS/ReservationSystem.git "$env:TEMP\ikore-l5c\ReservationSystem"
cargo build --release --locked --workspace --features ikore-test-support/sky-baseline --bin ikore-mcp --example sky_real_repo
# Required because bridge_binary() looks beside the executable (or parent for deps/, not examples/):
Copy-Item -LiteralPath target\release\ikore-mcp.exe -Destination target\release\examples\ikore-mcp.exe -Force
# Run 1-2 first (or --phase all for 3 runs), then --phase run3-and-finalize:
.\target\release\examples\sky_real_repo.exe "$env:TEMP\ikore-l5c\ReservationSystem" "$env:TEMP\ikore-l5c\data" quality\sky-layer5-reservationsystem-questions-2026-12-06.json "$env:TEMP\ikore-l5c\runs12.json" --phase runs12
.\target\release\examples\sky_real_repo.exe "$env:TEMP\ikore-l5c\ReservationSystem" "$env:TEMP\ikore-l5c\data" quality\sky-layer5-reservationsystem-questions-2026-12-06.json "$env:TEMP\ikore-l5c\correction.json" --phase run3-and-finalize
# Re-run replay/coverage/questions deterministically with zero extra CLI calls:
.\target\release\examples\sky_real_repo.exe "$env:TEMP\ikore-l5c\ReservationSystem" "$env:TEMP\ikore-l5c\data" quality\sky-layer5-reservationsystem-questions-2026-12-06.json "$env:TEMP\ikore-l5c\correction.json" --phase finalize-only
```

The 2026-12-07 Layer 5 correction also added default-suite regression tests for
MCP Coordinate schema examples against real `F1`–`F5` validation and resolution
plus `default_coordinates_config()` constants (`5-Q21`), startup recovery
cleanup of orphaned `.sky-tmp-<ULID>` / `recovery/.sky-stage-<ULID>` staging
files and human-edit watcher filtering in real Git repositories without editing
user `.gitignore` (`5-Q24`), and under-sampled `not_exercised` acceptance
verdicts (`5-Q22`).

The Git staging recovery test and `AppCore::shutdown` Sky lifecycle tests reopen
projects with a real Git Observatory. Before releasing a temporary checkout,
`SkyApp::shutdown` (`shutdown_sky_app` / `AppCore::shutdown`) must stop and join
both watcher worker threads and all in-flight asynchronous project-open rebuild
workers, release the Sky registry entry and keep post-shutdown watcher/rebuild
calls inert so no late Git branch query can outlive the test process. Run
`cargo nt --profile strict -E 'test(=sky_host::human_edit_watcher::tests::open_project_cleans_orphaned_staging_temps_and_watcher_ignores_them_in_git_repo) | test(=app_core::tests::shutdown_drains_opened_git_project_watchers_and_open_rebuild_before_returning)'`
and check for both failed tests and leaked child processes.

Forward-only migration `V86__sky_layer5_state.sql` (`5-Q12`, covered by
`serial_upgrade::v85_to_v86_*`, latest migration = 86) persists durable
`base_changed` pause requests and auto-revert red banners across restarts.
Project-open Observatory rebuild runs asynchronously (`"Sky: indexing"` +
degraded lexical search) after `open_rebuild` measured `p95 > 2 s` at
`N = 1,000` (`4.40 s`) and `N = 10,000` (`26.10 s`). All search parameters in
`crates/ikore-sky/src/search/params.rs` remain at their provisional values
(0 changes accepted across 2-pass coordinate descent and HNSW `ef_search`
verification), keeping `frozenBase` unchanged at
`aa74df498a0a6fe67df91129745203e536c57003`. Full evidence and repeat commands
are in [quality/sky-layer5-2026-12-06.md](../quality/sky-layer5-2026-12-06.md).

## MCP diagnostic confidentiality (REV-0002 C004)

The MCP regression tests send JSON-RPC failures through anonymous pipes and the
gateway's real SQLite persistence. Initialize, tool listing and granted tool-call
errors contain both an opaque declared environment value and a recognizable
synthetic token. The checks cover returned errors, stored connection/use errors,
the server projection Settings reloads, credential-store failures and error
source chains. Debug checks cover the launch, save request and actual UI form.
Command and argument fields also hold synthetic sentinels; the native form is
not saved or launched. The existing legacy-reload test contains a round-trip
matrix for all closed categories, signed RPC limits/canonicalization, invalid
numbers and appended free text; stored historical rows remain byte-for-byte.
Legacy free-form connection errors are omitted on read without rewriting their
historical rows. New diagnostics retain static categories and numeric RPC/SQLite
codes; no external message body is needed to identify the failure.

```powershell
cargo test --locked -p ikore-core --lib mcp:: -- --test-threads=2
cargo test --locked -p ikore-ui --lib the_mcp_page_lists_servers_tools_and_the_form -- --test-threads=2
```

These selections accompany the complete workspace regression gate. They use
temporary databases, an injected memory store and pipes, without the OS keyring,
an MCP executable, a provider request or any paid service. They do not qualify
the separate MCP deadline/process cleanup or credential-deletion actions.

## Guided recovery evidence (I1)

`composition_recovery_context` exercises two actual failing host checks,
preservation of unpublished tests, immutable history and an empty-guidance Code
revision across restart. The recovery unit tests cover changed candidate bytes,
capture limits, Unicode and fenced untrusted diagnostics. `serial_upgrade`
includes populated V65-to-V66 compatibility; the native layout test keeps the
validation evidence and recovery controls accessible at 960×640.
The existing SQLite WAL test now expects schema 66 while retaining all three
page-size cases, snapshot isolation, rollback, reopen and integrity checks.

```powershell
cargo test --locked -p ikore-core --lib orchestration::composition::recovery -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large composition_recovery_context:: -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large serial_upgrade::v65_to_v66 -- --test-threads=2
cargo test --locked -p ikore-ui --lib validation_failure_evidence -- --test-threads=2
```

These focused selections accompany the complete workspace regression gate.
The [behavior and limits](guided-test-recovery.md) distinguish I1 from later
semantic recovery routes. Actual results are in the
[validation report](../quality/guided-test-recovery-i1-2026-11-11.md).

Run commands from the workspace root. `rust-toolchain.toml` pins Rust 1.98.0.
The desktop application and GPUI validation target Windows x64.

## Review Brief Visualizer clarity

The Visualizer prompt test checks that its optional checkpoint note leads with
the most decision-relevant point, explains practical relevance only when the
brief supports it, uses plain language and remains within its advisory role.
Reference validation tests continue to ensure that every note points to known
brief content. This agent summarizes an existing native Review Brief; it does
not turn Markdown plans into HTML, choose the layout, or invent counts, status,
priority or consequences.

```powershell
cargo test --locked -p ikore-core --lib orchestration::review_brief::tests::the_visualizer_prompt_explains_relevance_without_exceeding_its_advisory_role -- --test-threads=2
cargo test --locked -p ikore-core --lib orchestration::review_brief::tests::a_valid_visualization_resolves_its_references_to_brief_labels -- --test-threads=2
```

## Forge assumption reviews

The discovery tests exercise the three-question allowance across replies, an
explicit new round after restart, and the assumption schemas for both provider
formats. Host tests cover a conflicting retention policy, duplicate IDs, stale
revisions, replayed flags, and Unicode answers in the published plan. The native
Forge test saves the current draft as an answer and verifies that reviewing an
assumption opens no model turn.

```powershell
cargo test --locked -p ikore-core -p ikore-ui forge_assumptions
```

## Local commands

Prefer the [test tiers](#test-tiers) and `cargo nt`. The legacy libtest
aliases in [.cargo/config.toml](../.cargo/config.toml) remain for older
prompts and scripts. They use `--locked` and two test threads per binary, and
they run binaries one after another, about five times slower than nextest on
the whole workspace. Many focused selections below still use `cargo test`
syntax; `cargo nt -E 'test(/<filter>/)'` selects the same tests.

| Command | Selection |
|---|---|
| `cargo test-contracts` | Shared contracts and serialization compatibility |
| `cargo test-terminal` | Shared contracts and native terminal subsystem |
| `cargo test-core` | Shared contracts, terminal and core host integration |
| `cargo test-ui` | UI |
| `cargo test-editor` | Editor and consuming UI |
| `cargo test-support` | Harnesses, integration tests and consuming UI |
| `cargo test-all` | Complete workspace, including test-enabled examples and doctests |
| `cargo test-unit` | Workspace `lib` and `bin` tests (CI `unit` job) |
| `cargo test-integration` | `tests/` targets and the `pulsation_ui_fixture` example (CI `integration` job) |
| `cargo test-headless` | Crates without GPUI, run by the Docker harness |

`test-unit`, `test-integration` and `cargo test --locked --workspace --doc`
together select the same tests as `test-all`.

Use the `fast` tier during development. For a complete delivery, run the `full`
tier. It covers these checks with nextest instead of `cargo test-all`:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo nt
cargo test --locked --workspace --doc
```

`cargo test` without workspace/package selection uses only `default-members`
(`ikore-app`). Testing a package does not execute its dependencies' tests.
Confirm that a filter selects real tests before using it:

```powershell
cargo test --locked -p ikore-core --lib usage:: -- --list
cargo test --locked -p ikore-core --lib usage:: -- --test-threads=2
```

Aliases already contain `--`; use `cargo test-ui --list` without adding a second
separator. Keep each checkout's own `target/`. Compare timings only with the
same selection, toolchain, cache conditions and concurrency.

### Settings credential-save completion (REV-0002 C013 subdelivery)

The native `writes_secret_once_and_clears_input` test pauses its actual memory
credential store after counting the target attempt and before inserting it.
While paused it verifies the missing value, busy operation and already-cleared
input. After release it waits for this Save's success notice, the refreshed
connection's next version and key presence, no error and no in-flight operation.
The attempt counter alone is not completion evidence. The wall-clock watchdog
only detects missing progress in the external Tokio worker; there is no save
latency requirement or virtual GPUI timer in this wait.

Three fixture tests cover reference isolation, one-shot explicit release,
failure counts, unused-guard disarming and release during unwinding. The pause
is opt-in, local to the fixture and released by RAII, including on a RED panic;
ordinary credential-store behavior and counting of failed attempts are kept.

```powershell
cargo test --locked -p ikore-test-support --lib doubles::tests::credential_set_pause_ -- --test-threads=2
cargo test --locked -p ikore-ui --lib settings::tests::writes_secret_once_and_clears_input -- --test-threads=2 --exact
cargo test --locked -p ikore-ui --lib settings::tests:: -- --test-threads=2
```

The selections accompany the complete regression gate. This subdelivery
addresses the Settings test's completion race; it does not claim a causal fix
for the separate preview timing failure tracked by C013.

## Compression dependency security (REV-0002 C006)

The current workspace lock pins `libz-sys` 1.1.33, the patched floor for
RUSTSEC-2026-0544. The security regression compares the vulnerable 1.1.31 lock
with the minimal patched lock using the same official cargo-audit executable
and identified RustSec snapshot, without advisory ignores. This tests the
advisory condition rather than adding a unit test that repeats a version string.
Informational maintenance warnings remain visible and have separate follow-up.

On Windows, the application's normal/build graph excludes this package; GPUI's
development/test-support chain uses it through git2/libgit2-sys. Validation must
therefore include that development selection and the complete workspace suite,
as well as the technical license/source audit. A successful advisory audit is
not a gzip exploit reproduction or a binary-distribution approval.

```powershell
cargo tree --locked --offline --target x86_64-pc-windows-msvc -p ikore-app -e normal,build --prefix none
cargo tree --locked --offline --target x86_64-pc-windows-msvc --workspace -e normal,build,dev -i libz-sys
./scripts/audit-supply-chain.ps1
```

The review's paired audit retains its database revision and RED/GREEN outputs.
For a routine audit against the current advisory database, use
`./scripts/audit-advisories.ps1`. Historical qualification lock snapshots remain
dated evidence; the change applies to the workspace's active `Cargo.lock`.

## SQLite security and compatibility

The `persistence_service::sqlite_runtime_tests` selection checks the linked
engine against SQLite 3.54.0, the security floor for RUSTSEC-2026-0459. A
separate behavioral test uses 512, 4096 and 65536 byte pages with real WAL
files, multiline Unicode payloads, reader snapshots, committed writes and
rollback. It runs the application's migrations while the WAL is live, reopens
the database and checks content, unchanged migration history, integrity and
foreign keys. It does not claim to reproduce the crafted-file memory leak;
the linked-version check and advisory audit enforce the patched engine.
Unsigned revision/counter coverage retains `fallible_uint` conversions, tests
zero and the largest signed SQLite integer, and rejects negative reads and
overflowing unsigned writes instead of wrapping them.
Migration-fixture coverage verifies that every supported V1-V13 target stops
at exactly the requested version with no later migrations, and rejects zero,
unsupported and overflowing targets before converting to the migrator's signed
version type. Existing application upgrade tests still run in the full suite.
The [Companion record](../quality/companion-dock-validation-2026-11-06.md)
records executed results and the complete regression gate.

## Paragraph layout and fractional DPI

The `selectable_message::tests::paragraph_fusion_` selection compares the
production paragraph renderer with a literal copy of the previous tree.
It checks real Taffy-node reduction, exact geometry/carets/styles, intrinsic
constraints, accumulated height, native wrap thresholds and full clipboard
selection in both directions. The test window uses actual scale factors
1.0/1.25/1.5/1.75/2.0 through its resize callback, rather than substituting rem
size for DPI. Assistant/user layout harnesses cover the relevant geometry;
they do not instantiate the full application or certify physical Windows fonts.
Each drag direction and SelectAll start with a click-collapsed selection and
a fresh clipboard sentinel. Copy with that empty selection must preserve the
sentinel, so neither a stale range nor an earlier clipboard value can conceal
an ineffective gesture. The subsequent copy must produce the complete text.

The last drag point lies in the final paragraph's bottom margin, after the
last caret. The initial draft ended inside a rounded right edge and omitted
the final character even with the legacy renderer; the corrected gesture
keeps the complete-text assertion. The corrected RED passed three cases and
failed only the expected three-versus-two node assertion. The first GREEN
passed all four. Full workspace/native/speed results remain in the
[Companion record](../quality/companion-dock-validation-2026-11-06.md).

GPUI's private `dpi_and_layout_tests` separately check default scale 2.0,
real resize/DPI propagation, rejection before mutation of invalid scales,
and the real frame-node getter. That getter is compiled only for tests or
`test-support`, and returns `None` while the layout engine is temporarily
taken for measurement. Private vendor tests require the temporary offline
harness; dependency tests are not executed by normal UI tests.

## Isolation

Automatic Codex calls confined to host-selected context must retain the local
rollout used to verify model-less public item events. The hardening tests cover
all three modes across official backends; CLI executor fixtures reject
`--ephemeral` for Feature discovery and Notes Scribe (`Documentation Reconciler`
was retired in Sky slice 4i), and require it for actual Companion rounds.
Missing or changed model evidence continues to fail closed. The opt-in
`authenticated_codex_turn_context_model_smoke` qualifies pipeline and those
three automatic roles against a signed-in Codex CLI using synthetic prompts.
See the [2026-10-31 validation record](../quality/codex-host-context-model-evidence-2026-10-31.md).

Forge Incubation regression coverage checks multiline composer geometry at
narrow and wide widths, explicit file-path requests reaching one ordinary
Feature Agent turn, replay without reopening or redispatch, and duplicate
pending-decision prevention. Discovery context tests keep the full current
feature, brief and developer message while omitting only older whole
conversation turns to fit the configured character budget. An oversized
required context must still fail before a provider call. See the
[2026-10-31 follow-up record](../quality/forge-incubation-path-context-validation-2026-10-31.md)
for execution status and limits.

Forge destination regressions cover automatic file planning for greenfield,
existing and manifest-only projects; documented architecture decisions for
unknown stacks; optional manual overrides; bounded/truncated inventories; and
rejection of traversal, directories, private/generated/policy paths and links.
Batch budget tests count the shared model-facing projection in Unicode
characters, preserve selected criteria and approved scope, exercise exact
limits and v3/v4 capacity, and keep unselected backlog drafts from blocking
legacy handoffs. Integration scenarios cover frozen destination propagation,
unchanged approved revisions, request replay and older manifests. Native UI
scenarios cover automatic destination guidance, optional overrides and
approval/wave refresh without a restart. See the
[2026-11-02 record](../quality/forge-destinations-validation-2026-11-02.md)
for which checks have actually run. Focused selections are:

```powershell
cargo test --locked -p ikore-core --lib feature_forge::batch_budget -- --test-threads=2
cargo test --locked -p ikore-core --lib feature_forge::destinations -- --test-threads=2
cargo test --locked -p ikore-core --lib feature_forge::tests -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large composition_validation:: -- --test-threads=2
cargo test --locked -p ikore-ui forge::tests -- --test-threads=2
```

Focused success does not replace the complete workspace regression gate.

Use temporary directories, ephemeral SQLite databases, isolated keyrings and
controlled loopback providers. Opt-in tests requiring authenticated CLIs,
external services or paid quota retain their documented manual prerequisites.
Do not run ignored tests merely to increase the passing count.

- `ikore-test-support::integration_large unified_admission::f28_q2_measure_real_cli_idle_memory`
  (`#[ignore]`, Windows): measures zero-token idle Job-Object memory for installed
  CLIs marked Ready (Claude Code, Codex, OpenCode) under `N140` pipeline hardening
  with open stdin and zero bytes written (report in
  `quality/f28-2a-cli-idle-memory-2026-12-15.md`).

For manual application checks, use an isolated profile:

```powershell
$env:IKORE_DATA_DIR = "$PWD\target\dev-data"
cargo run -p ikore-app
```

## Complete gate and current evidence

### Companion dock and feature starts

The [2026-11-06 Companion record](../quality/companion-dock-validation-2026-11-06.md)
tracks qualification of the dock, durable drafts, decision projection and
Approve and start. Until that record contains executed results, the scenarios
below describe required coverage, not a passing delivery gate.

- Chat state tests cover simultaneous conversations, inactive-conversation
  replies, isolated cancellation/error state, non-destructive same-project
  refresh and stale project/generation results.
- Flow guidance tests reject stale, reserved, unplanned and dependency-blocked
  tasks, preserve standalone tasks, honor known backend/reconciliation blockers
  and select a bounded dependency-ordered batch. Approved features outside the
  current wave lead to Plan waves rather than a misleading Compose action.
- Core dock tests cover monotonic layout/draft updates, empty versioned draft
  tombstones, size boundaries, project/conversation ownership and deletion.
- Decision tests cover every supported kind, stale identities, project scope,
  lazy resolution links and read-only projection. Native checks cover opening
  once without taking focus, badge-only restoration and unchanged guarded
  domain actions.
- Forge tests cover read-only composite preview, wave/dependency/model blockers,
  approval preserved after a later failure, restart/retry recovery, changed
  request input, stale revisions and concurrent replay producing one pulsation.
  A deterministic race advances the feature after task selection is frozen:
  an older start command must neither plan the new revision nor report it as
  planned, including when the new revision is already in Current.
  Question tests cover old payloads, bounded option/recommendation references,
  durable metadata with the same invocation count, and selection that only
  fills the composer for the current discovery turn.
  Transaction regressions verify that preflight sees uncommitted route/provider
  changes on its supplied connection, and that repeated preview reads complete
  while a worker writes, without a nested-reader/committing-writer lock cycle.
- Native layout/smoke scenarios use 960x640 and 1440x900 windows, narrow windows
  and display scaling. Check multiple streams, close/minimize/expand, draft
  restoration and approval shortcuts while an input has focus.
  The large-history launcher test sends a complete Space keydown/keyup gesture:
  keydown alone must not activate, and keyup must close the focused launcher
  exactly once. Pulsation badges deduplicate checkpoints by pulsation while
  keeping the artifact-review count separate from failures and clarifications.
  Composer regressions retain multiline geometry when opening full Chat from
  navigation or Expand, mount the shared input in one surface, and list only
  minimized or overflow topics under Reopen. Alias regressions open history
  over a linked decision, bind a decision after its chat was opened and restore
  legacy layouts in either alias order. They retain one canonical decision
  window, the same composer and unsent drafts, without merging distinct cards.
  Focus regressions send full shortcut down/up gestures before and after hiding
  the dock, closing/minimizing a focused topic, binding Ask Companion or replacing
  Send with Cancel, including changes rendered while the window is inactive.
  A persistent dock ancestor recovers only the same removed child's focus,
  without activating the window; full Chat focus, explicit blur followed by
  removal, and automatic decision opening remain unaffected.
  Unicode input fixtures use Rust escapes for language-specific characters so
  the English-source guard remains enforced without losing Unicode coverage.
  Selectable-message regressions retain unchanged text-piece measurements
  across streamed appends, invalidate inherited text style and rem changes,
  remeasure wrapped text when width becomes unconstrained, and preserve full
  Unicode/table/diff selection and copy through redraws and resizing. Selected
  pieces rebuild their consumed highlight recipe on every layout request.
  The borrowed Markdown renderer passes original paragraph/table storage to
  its callback, preserves complete code/list formatting, and owns text only
  when a cached piece changes. Message buffers reserve capacity without
  omitting any blocks or clipboard content. The separate owned renderer still
  moves its original string storage; parity tests compare block geometry for
  headings, paragraphs, tables, labelled/unlabelled code, quotes, lists and rules.
  Measurement-cache tests use test-support-only miss/retention counters to
  verify repeated exact constraints reuse complete measurements, the four-state
  limit and LRU eviction. Wrapping and truncation widths are independent keys;
  restored states retain Unicode text, hit testing and ellipsis geometry, while
  style/rem changes discard every retained state.
  HVC-GPUI-008 also has six private vendor paint tests in
  `text_system::line::tests`. They inspect Scene operations and the private
  font-metric cache to prove no-color backgrounds skip the font backend while
  preserving empty layers, colored/transparent backgrounds, wrapped Unicode,
  foreground decorations and overlapping order/replay. They are separate from
  `cargo test-all`, since the vendored dependency is not a workspace member.
  The recorded test-only harness temporarily adds GPUI membership, omits three
  unused development-dependency blocks and resolves only existing lock edges;
  all package names/versions/sources/checksums remain identical. The command is
  `cargo test --offline --locked -p gpui --lib --no-default-features --features
  test-support,windows-manifest text_system::line::tests -- --test-threads=2`.
  Backups, the precise harness diff and RED/GREEN logs are in
  `target/companion-final/no-background-2026-11-09/`. Restore manifests and the
  lock byte for byte before normal delivery checks; these test-support features
  do not qualify the production release build.
  HVC-GPUI-009 extends that private selection to 12 cases. A private `cfg(test)`
  visit counter proves off-envelope lines avoid the old glyph loop; tests also
  retain overhang, subpixel/strict boundary contact, a partially visible wrapped
  emoji and taller font, every `Some` decoration, invalid-input fallback and
  exact Scene order/replay. Enumeration checks the envelope against the old
  row predicate using repeated floating-point additions. After the focused
  GREEN, all 82 vendor library tests were listed and passed with the same
  offline/locked features, without a test-name filter. Their logs are in
  `target/companion-final/vertical-culling-2026-11-09/`. The 12 cases are included
  in those 82; neither count is part of the default workspace-suite count.
  Shutdown coverage delays an
  admitted Forge answer until closing, then verifies the final empty draft
  tombstones, newer unsent edits and refused submissions. Chat shutdown retains
  Send/Create admissions while dropping read/cancel/delete tasks. These flushes
  remain subject to GPUI's existing 100 ms shutdown deadline.

List before filtering, then run the whole workspace regression suite. The new
core Forge scenarios can be selected with `approve_and_start`,
`structured_feature_questions` and `discovery_question_details`; the GPUI
scenario is `selecting_a_question_option_only_fills_the_composer_for_the_current_turn`.
Only a complete Stage 7 gate and the separately recorded speed comparison
qualify delivery. Simulated provider responses do not establish real-model
quality or end-to-end provider latency.

The speed-report contract has a separate PowerShell 5-compatible regression
suite: `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/tests/gate-speed-tests.ps1`.
It rejects missing/null/non-finite samples, unequal pairing, incorrect probe/UI
schemas, incomplete streaming workload, wrong viewport dimensions, empty or
duplicate fixture observations, non-boolean outcomes and invocation/intervention
regressions. The full gate measures one frozen composition canary across four
arms in every paired sample, then checks full held-out correctness/call parity.
Artifacts are hashed before measurement and checked again afterwards.

```powershell
powershell -ExecutionPolicy Bypass -File scripts/gate-stage7.ps1
```

The gate includes structure, formatting, strict Clippy, workspace tests,
release build, Windows smoke and dependency audits. Skipping an audit does not
certify a complete passing gate.

The [2026-10-23 boundary validation](../quality/rust-boundaries-validation-2026-10-23.md)
records 1,421 passing tests, zero failures and 13 ignored tests across all 45
default workspace targets. Execution used three disjoint selections: the
workspace excluding core, core library tests and core doctests. The isolated
collectors-disabled selection additionally passed ten contract tests and 181
terminal tests, with one ignored test.

Strict workspace/all-target Clippy, formatting, crate boundaries and the
public app build without collectors passed. Nine RustSec findings remain
identical to the original lockfile under the same advisory database; binary
distribution policy remains blocking. See the dated report for release/smoke,
build measurements and the unverified local Docker execution. The
[2026-10-17 integration report](../quality/main-merge-validation-2026-10-17.md)
retains the earlier baseline and its then-current advisory count.

## Linux and Docker

The [Docker Compose services](../docker-compose.yml) run headless
contracts/terminal/core/editor/test-support tools. They are one-shot and behind profiles, so
`docker compose up` starts nothing:

```powershell
docker compose --profile tools build
docker compose --profile tools run --rm test-runner
docker compose --profile tools run --rm cargo-check
docker compose --profile tools run --rm clippy-check
docker compose --profile tools run --rm fmt-check
```

`test-runner` runs `cargo test-headless`. To reproduce the CI image and its unprivileged test user on Linux, match the
container user with the owner of the checkout and prepare the mounted cache:

```bash
export IKORE_DOCKER_UID="$(id -u)" IKORE_DOCKER_GID="$(id -g)"
mkdir -p .ci-cache/{registry,git,target}
docker compose -f docker-compose.yml -f docker-compose.ci.yml --profile ci build test-runner
docker compose -f docker-compose.yml -f docker-compose.ci.yml --profile ci run --rm cargo-check
docker compose -f docker-compose.yml -f docker-compose.ci.yml --profile ci run --rm test-runner cargo nextest-headless
docker compose -f docker-compose.yml -f docker-compose.ci.yml --profile ci run --rm test-runner cargo doctest-headless
```

The Sky recovery fixtures block atomic replacement via the parent directory on
POSIX and via a read-only destination on Windows. The Docker suite runs
the CLI fixtures with native executable names. The CI test service mounts its
temporary directory in memory so concurrent SQLite fixtures can acquire
locks promptly. The Windows suite covers Job
Object termination of grandchildren. The live Sky CLI qualification reports
an unsupported platform on Linux. See the [quality index](../quality/README.md)
for recorded evidence.

## Continuous integration

[CI](../.github/workflows/ci.yml) runs the technical gates on every pull
request, including documentation-only changes and fork PRs once
GitHub approves the run. It also runs on pushes to `main`, manual dispatch,
and merge groups. A new commit cancels the previous run of the same PR.

On Dependabot PRs, Windows workspace Clippy checks compilation and warnings
before the test slices, release, Sky, Docker and remaining Windows quality
checks start. RustSec and the license and source audit can finish in parallel
with this preflight. After it passes, the remaining gates run in parallel.
When it fails, the skipped gates make `CI Required` fail. On other events and
PRs, the usual Windows quality job runs workspace Clippy in parallel with
the other gates.

Dependabot can keep two Cargo version-update PRs and one GitHub Actions
version-update PR open at a time. Cargo groups minor and patch updates. A
breaking update, including a move to a new `0.x` compatibility line, is
handled in a dedicated PR. Security updates follow Dependabot's separate
policy.

| Parallel job | Coverage |
| --- | --- |
| Windows quality and feature isolation | Formatting, GPUI/Rust structure, crate boundaries, strict workspace Clippy, and the desktop check without default features and an isolated single-profile rehearsal with the CLI fixture. |
| Windows unit, integration and doctests | Three Nextest slices on separate runners with two concurrent tests each. Together they cover every default workspace target, including GPUI, migrations, and the UI fixture. The first slice runs all workspace doctests. |
| Windows release build and smoke | The locked release build and the GPUI smoke that starts the app, initializes an isolated database, and observes a clean shutdown. |
| Sky contracts and benchmark fixtures | The frozen Sky suite with all Layer 4 slices green, static checks, and Clippy and fixture tests with the `sky-baseline` feature. |
| Linux headless Docker | Build the CI image and compile all supported targets. Run Nextest and the headless doctests as an unprivileged user. |
| RustSec, licenses and sources | Audit the lockfile for advisories and check licenses and registry sources in the Windows dependency graph. RustSec also runs weekly in [Security](../.github/workflows/security.yml). |

Branch protection on `main` uses `CI Required`. This check validates the
direct dependencies of the `required` job.
Its [validator](../scripts/check-ci-results.ps1) requires exactly one entry
for each of `windows-quality`, `windows-tests`, `windows-release`, `sky`,
`linux`, `advisories` and `supply-chain`. Each must have a single string
`result` equal to `success`. Names and outcomes are case-sensitive.
Missing, renamed, duplicate and extra jobs fail the check, as do failures,
cancellations, skips and malformed results. The Dependabot preflight is
an indirect dependency, so it does not belong in this map.

GitHub sends one aggregate result for `windows-tests`. The
[gate tests](../scripts/tests/ci-required-tests.ps1) exercise the environment
input and invalid payloads. They also check the workflow's inline `needs`
list, the handoff to the validator and the three Windows slices. The
[partition tests](../scripts/tests/test-tier-partition-tests.ps1) verify
the selected Nextest slices and a single doctest run. Run both with PowerShell 7
when changing CI. Keep both tests in sync with any intentional matrix change.

```powershell
pwsh -NoProfile -File scripts/tests/ci-required-tests.ps1
pwsh -NoProfile -File scripts/tests/test-tier-partition-tests.ps1
```

The Windows and Linux test jobs fail when nextest reports a test that passed only on
retry. Use the JUnit report and [strict reproduction](#flaky-tests) to
investigate, then verify the entire suite with a clean run. The Windows pipe
test compares the complete live DACL with the current user's descriptor in
Windows' canonical SDDL. The Sky watcher test exercises shutdown from the
watcher's own thread. The Brownfield fixture checks that mapping drains and
waits for a new, complete resolution fingerprint after a source edit.
The workspace watcher regression checks that opening a source for reading
does not schedule maintenance and that writes still trigger a change event.
Mapping and resolution each have a 30-second stall watchdog and a two-minute
ceiling while batches make progress. The pulsation fixture checks the
edited content of the accepted handoff and checks the prepared source hash
if preparation is reused after the edit. The prompt inventory runs each
pipeline scenario independently against both arms. Composition and stage
failure fixtures allow time for validation subprocesses and provider retries.
The loopback provider discards incomplete requests without consuming a reply.
The stale CLI discovery fixture reads the cached snapshot twice on a
single-threaded Tokio runtime before it yields to the queued rescan.
The branch-switch concurrency fixture waits for the initial index rebuild
before testing which jobs can claim work during a switch.

The workflow stores test, smoke, Sky and audit reports for 14 days. The
[binary distribution policy](../quality/distribution-policy.json) blocks
publishing the desktop executable.

Cargo dependencies are cached per job where builds benefit from reuse. Pushes
to `main` populate the shared caches. Debug information and incremental
compilation are off on hosted runners to reduce disk use. The longest job
budget is 165 minutes, plus queue time and the final status check. See the
run's job timings for the measured result.

## Secret sanitization qualification

[Secret sanitization](secret-sanitization.md) describes the source/projection and
publication contracts. Relevant tests are in `secret_redactor`, `sanitization`,
CLI/Companion transport fixtures, composition and the review UI. The measured
scanner probe is hermetic:

```powershell
cargo run --locked -p ikore-core --example secret_sanitization_benchmark
```

The probe reports its build profile, sizes and timings. Whole-process peak memory
is measured separately; scanner timing is not a claim about provider latency or
the complete desktop application's memory.

## Integrator review boundary

[Review policy](review-policy.md) describes the reviewer's classified inputs,
evidence gaps, `REVIEW.md` and revision rounds. Pure rules are tested next to
`review_boundary`, `review_policy`, `line_diff`, `settings` and the recipes;
publication protection and base capture in `serial_tests`; the full pipeline in
`ikore-test-support/tests/integration_large/composition_review.rs`, which also runs the reviewer
through an official CLI fixture and a Custom adapter; V51 in `serial_upgrade`;
the Review tab in the `hitl` and layout tests. Every run is hermetic:

```powershell
cargo test --locked -p ikore-test-support --test integration_large composition_review:: -- --test-threads=2
```

## Tool policy, risk, pre-flight and documentation drift

ADR-034 tests sit next to their rules: the scope table in `ikore-contracts`
`contracts`, the declared policies in `composition::policy`, the CLI refusal
in `ikore-terminal` `terminals::tests`; risk and coverage in
`composition::risk`, `review_boundary`, `review_policy` and
`ikore-test-support/tests/integration_large/composition_review.rs`; the Forge pre-flight in
`feature_forge::preflight` (reading Sky decisions via the `host_internal` API
plus `PROJECT_AGENT.md`) and the Forge tests (`persistence_service::forge_batches`);
V52, V53 and the V84-to-V85 legacy retirement in `serial_upgrade`; the screens in
the `forge`, `hitl` and layout tests. Legacy M5 whole-file documentation
reconciliation (`doc_reconciliation`, `doc_drift` UI and the
`DocumentationReconciler` execution route) was retired in Sky slice 4i and
replaced by Star-level `docs_stale` events emitted transactionally from Sky:

```powershell
cargo nt -E 'package(ikore-core) & (test(/feature_forge::preflight/) | test(/forge_batches/))'
cargo nt -E 'binary(serial_upgrade)'
```

Legacy `documentation_reconciler` pipeline JSON and historical rows remain
readable, while execution is rejected with the retired-role warning (covered by
`sky_red_tests` and `custom_pipelines::tests`).

## Execution mandates

ADR-035 M1 keeps its pure rules in `orchestration::mandate` (derivation,
canonical digests, the write, transport, executor and check checks, and a
generated-envelope property test) and its host transactions in
`persistence_service::mandate_persistence` (acceptance and publication refusals,
receipts, the preview, the transport amendment, the frozen budget). The full v4
pipeline runs in `ikore-test-support/tests/integration_large/execution_mandate.rs`; V59 is in
`serial_upgrade`; the grants card in the layout tests. The receipts of the CLI
fallback, clarification and path-confirmation decisions are asserted in those
flows' own tests, and the project-deletion test covers the V59 rows:

```powershell
cargo test --locked -p ikore-core --lib mandate -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large execution_mandate:: -- --test-threads=2
```

## Trust layers

ADR-035 M2 keeps the state rules in `orchestration::layers` (one table test per
trigger and threshold edge, legacy and new pulsations, order independence, the
50-item cut) and the reader in `persistence_service::layers_persistence` (a
composed pulsation's mandate, writes and refusals, a tampered mandate, the
detail read under a concurrent writer). `ikore-test-support/tests/integration_large/trust_layers.rs`
follows a v4 pulsation from the Specification to the end and provokes a model
other than the one requested, a spent repair budget and a failed required
check. The panel, the brief card and the header dot are in the layout tests,
and the report's golden file carries the Layers section. The cost probe builds
a pulsation at the batch limits and times reading and deriving the layers:

```powershell
cargo test --locked -p ikore-core --lib layers -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large trust_layers:: -- --test-threads=2
cargo run --locked --release -p ikore-core --example layers_benchmark
```

## Scope requests

ADR-035 M4 keeps the derivation in `orchestration::mandate::scope` (one table
test per refusal rule, a mixed request, the path, request and budget limits,
the risk with the granted files, a Test unit's roles, the amendment of the
mandate) and the host in `persistence_service::scope_persistence`.
`ikore-test-support/tests/integration_large/scope_escalation.rs` runs a v4 pulsation whose Code
unit asks for a file it only reads: the grant, the new mandate revision and
receipt, the shared budget and the publication; a file changed after the
request; another decision declining it; a Test unit asking for a production
file; a restart between the grant and the dispatch; and a revision that
supersedes the grant. V61 is in `serial_upgrade`; the card, the stale message
and the button are in the layout tests:

```powershell
cargo test --locked -p ikore-core --lib scope -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large scope_escalation:: -- --test-threads=2
```

## Attestations

ADR-036 M3 keeps the pure parts in `attestation` (the DSSE pre-authentication
encoding, a golden vector signed with a fixed test seed, envelope tampering,
the key's stored form) and the host in
`persistence_service::attestation_persistence` (sealing once and after the
publications settle, outcomes, the sealing switch, an unavailable, missing or
replaced key, rotation, the immutability trigger, the size cap, a failed
derivation and its retry, a restart before the seal, tampered rows, envelope
and files, export and import, and a scan of every table for the private key).
`ikore-test-support/tests/integration_large/attestation.rs` seals a v4 pulsation that finishes and
one aborted after writing, and checks the report's Provenance section. V60 is
in `serial_upgrade`; the card, the list mark and the Security page are in the
layout tests; the report's golden file carries the Provenance section.

Every one of these tests keeps the key in memory. Unit tests of `ikore-core` that
build a service on the default store never reach the operating system's
credential store: under `cfg(test)` it reads as empty and refuses writes. The
one test that uses the Windows Credential Manager is ignored by default and
writes only under the test service `ikore.attestation-test`, removing
the entry afterwards. Run it only when you want to check the real store:

```powershell
cargo test --locked -p ikore-core --lib attestation -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large attestation:: -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large attestation:: -- --ignored --test-threads=1
```

To check a real bundle with OpenSSL as [attestation.md](attestation.md)
describes, set `IKORE_ATTESTATION_OUT` (or legacy `HVC_ATTESTATION_OUT`) to a folder before the integration test;
it saves the finished pulsation's bundle and public key there.

## Governance metrics and visual checks

`analyze_pulsation` (and `scripts/analyze-pulsation.ps1`) prints a Governance
block: mandate revisions by cause, writes and dispatches the mandate refused
(a healthy run has none, and the text says so when there are), scope requests
by state with the grant rate, the files granted and the time parked, and the
attestation's state, statement size and seal latency. A database older than
V59 gets nulls. `governance_tolerates_an_older_database_and_flags_refused_writes`
covers the block on its own, and `scope_escalation` reads it back after a
grant.

`review_brief_fixture` prepares the screens for a manual pass in the real
app: `--scope-request` makes the code unit ask for `src/util.rs` and grants
it, `--stage scope` parks with the request pending, and `--stage done` waits
for the signed record. Start `ikore` with the printed `IKORE_DATA_DIR`.
The fixture keeps its signing key in memory, so the app shows the sealed
record without reading the credential store; avoid Settings → Security there,
which reads the real store.

A text that shares a flex row with other elements needs `flex_1().min_w_0()`,
and its neighbours `flex_shrink_0()`. With `min_w_0()` alone, GPUI can lay the
text out at zero width, one character per line. The layout tests of the
Feature 19 cards check each such text with `assert_readable`.

## Editor revisions, check output and voice setup

### Bounded workspace search (REV-0002 C007)

The `workspace_service::tests::search_bounded_` tests change or replace a file
after its metadata check, without sleeps. Search reads at most 4 MiB plus one
sentinel byte from each file. A counted synthetic reader checks the bytes
actually consumed, so reading the whole stream and rejecting it afterwards
does not satisfy the test. Oversized files are omitted completely and set the
existing `truncated` flag; they do not add matches or count as scanned files.
Files at the exact limit, Unicode positions, empty files, invalid UTF-8 and
removal between metadata and open have separate assertions. Invalid UTF-8 and
I/O errors retain their existing error behavior. This limits file reads, not
the process's total memory or concurrent filesystem authority.

`work_panel::tests::partial_search_results_do_not_claim_the_match_limit_was_reached`
checks that the UI says "partial results", including zero or one result, rather
than claiming the first 100 matches were shown. Existing search tests retain
substring/regex semantics, result limits and line/column positions; the work
panel's GPUI test covers the asynchronous request and result state.

```powershell
cargo test --locked -p ikore-core --lib workspace_service::tests::search_ -- --test-threads=2
cargo test --locked -p ikore-ui --lib work_panel::tests:: -- --test-threads=2
```

These focused selections accompany the complete workspace regression suite.

### Revision conflicts, command output and voice setup

The workspace revision is a SHA-256 over the resolved path and the bytes read,
so a same-size, same-mtime external edit is a conflict. `workspace_service`
tests cover that edit, another file or root with identical content, a change
while the temporary file is written, a concurrent creation and a deleted file.
The runner fixture `exit-leaving-child` exits while a child keeps its output
open; the receipt must end within the drain bounds and never pass. Voice setup tests use loopback servers that never answer or stall the body,
plus a runtime check cancelled mid-run:

```powershell
cargo test --locked -p ikore-core --lib workspace_service::tests -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large composition_validation:: -- --test-threads=2
cargo test-voice
```

On Linux the process tree is not contained, so the timeout test that checks
the grandchild stopped fails there by design; it no longer hangs the run.

## Terminal extraction and feature boundaries

Run `scripts/check-crate-boundaries.ps1` to inspect all Cargo edges. Pure
terminal tests do not depend on core or test-support. Integration tests retain
the real host policies and migrations.

The quota meter uses official CLI requests, local records and run events.
The workspace tests exercise fallback, empty data, persisted preferences,
forced refresh, cache and offline isolation. Historical endpoint source IDs
remain readable. The terminal has no direct dependency on zeroize. Other
crates still need it. Check the desktop independently and inspect the resolved
features in both graphs.

~~~powershell
cargo check --locked -p ikore-app --no-default-features --bins
cargo tree --locked --workspace -e features -i ikore-terminal
cargo tree --locked -p ikore-test-support --features bench-overrides -e features -i ikore-terminal
~~~

The default graph must exclude the effort override. Only the explicit benchmark
graph forwards it through core to terminal. See [ADR-031](adr/031-terminal-boundary.md).

## Canvas AI authoring candidate

The [authoring implementation](canvas-ai-authoring.md) is published on main in
[`92f03c4`](https://github.com/Nathan-dOS/Ikore/commit/92f03c43bd73521c9f4ee55c51c697ba84f557a8).
Its selected source tree excluded unrelated local voice changes. On 2026-10-29,
the complete suite passed 1,778 tests, zero failed, 16 ignored and zero filtered
across 55 target summaries in 2,023.458 seconds. All nine gate checks passed in
2,933.376 seconds, including the 806.453-second release build and 4.951-second
graceful Windows smoke with exit 0 and its temporary profile removed. All 884
source hashes and Git blobs were verified with zero drift. No task branch or
worktree was created. See the
[publication qualification](../quality/canvas-ai-publication-qualification-2026-10-29.json)
and [publication record](../quality/canvas-ai-publication-2026-10-29.md).
The earlier 1,782-test/887-source result belongs to the historical combined local
checkout; it is separate from this qualification of the published selection.
Focused selections are:

```powershell
cargo test --locked -p ikore-core --lib companion_drawings:: -- --test-threads=2
cargo test --locked -p ikore-core --lib chat_service::canvas_authoring::tests -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_fast canvas_semantics:: -- --test-threads=2
cargo test --locked -p ikore-test-support --test cli_executor canvas_cli_offer_requires_consent -- --test-threads=2
cargo test --locked -p ikore-terminal --lib companion_extracts_canvas_offer -- --test-threads=2
cargo test --locked -p ikore-ui canvas -- --test-threads=2
```

Core/controller tests cover closed schemas, legacy scenes, profile topology,
atomic batches, limits, authorization scope, expiry and idempotency. Durable-store
tests cover source hashes and unavailable sources, target admission/replay,
hidden staging, transactional publication/rollback, cancellation races, restart,
deleted-result tombstones and project cascade. Loopback API tests exercise scoped
tools, configuration drift and in-flight cancellation. The Windows CLI fixture
drives offers, consent and publication across supported backends without an
authenticated provider; it is not a live-model quality test.

The semantic service integration target checks sanitization, save/reopen,
duplication/reference remapping and export. Native UI tests cover explicit
approval/decline/stop, API and CLI target snapshots, stale/scoped callbacks,
restart/event hydration without navigation, explicit result opening, semantic
controls and geometry/semantic Undo/Redo. These selections overlap with the
complete suite and their counts must not be added together. The native semantic
control fixture also checks that warnings appear for an incomplete scene, clear
after a valid labeled addition and return on Undo. The completed gate included
`cargo test-all` and the checks documented above. Authenticated providers and
physical display/DPI/IME behavior remain unqualified; the optional document
resolver is not exposed. Actual results and execution limits are recorded in the
[publication record](../quality/canvas-ai-publication-2026-10-29.md).

Quota sources never touch a real account in tests: the meter is scripted
(`quota::meter_tests`), and `f28_quota_usage_request_e2e` starts the fixture CLI
as `claude`. The fixture answers `get_usage` with
`fixtures/cli/claude/current/usage.json`, or with `claude.fixture-usage.json`
beside the executable; the states `usage_error`, `usage_cut` and `usage_old` make
it fail. All numbers are invented.

Quota meter tests distinguish historical captured windows from live-window
fixtures. Tests needing live windows copy the fixture and set relative future
resets; captured files and production expiry rules remain unchanged.
`claude_run_events_keep_expired_windows_out_of_the_live_meter` separately checks
that expired windows stay out of the live meter. The historical workflow report retains the
time-dependent third gate failure and the 17-test focused correction result.

The `greenfield_principles` selection in `ikore-core` exercises Forge triage with a
workspace created by the real greenfield bootstrap and a scripted Feature Agent.
It checks the delivered prompt and the stored finding. Boundary fixtures cover
root precedence, case and separators, UTF-8 byte budgets, the aggregate budget,
changes to the effective digest, a refused root entry and a Windows junction.
Run `cargo test --locked -p ikore-core --lib greenfield_principles -- --test-threads=2`.

## Windows process control before execution (REV-0002 C013 subdelivery)

The terminal process-tree tests inspect the actual initial thread before its
release. A temporary, balanced suspension proves that it was already suspended;
the same hook verifies membership in the specific kill-on-close Job and absence
of the fixture's execution marker. After release, the fixture checks Unicode
arguments, environment, cwd and all three standard streams. Other cases cover
immediate exit, cleanup before assignment, injected pre-resume error and panic,
an unexpected suspend count, missing-executable classification and confirmed
exit of both parent and descendant when the Job is dropped. Native process
handles are retained for exit checks; sleeps and attempted-call counters are
not completion evidence.

```powershell
cargo test --locked -p ikore-terminal --lib terminals::process_tree:: -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large composition_validation:: -- --test-threads=2
cargo test --locked -p ikore-test-support --test integration_large composition_checks:: -- --test-threads=2
```

The integrations retain timeout, cancellation, inherited pipes, bounded logs,
literal hostile/Unicode/empty argv and reduced-environment coverage. Candidate
and baseline receipts for the immediate failing command must both preserve
exit code 2; a process-control error must not become a compiler failure. The
controlled native diagnostic separately compares already-exited versus live
children with valid retained handles. These focused selections accompany the
complete workspace gate and do not close C002's separate CLI drain work.

The suspended launch preserves `Command`'s Windows quoting, environment and
stdio handling on the pinned stable toolchain. Cleanup and Job ownership cover
ordinary errors and unwinding. Abrupt termination of the host before Job
assignment can still leave a suspended child; this is not atomic job-at-birth
or an operating system access sandbox.

## Feature 28 host lifecycle

Use disposable directories for every history fixture. Never start the desktop
against a personal data directory to exercise these cases. The migration tests
construct old or damaged files explicitly. Normal service fixtures use the
development-only migrated template. No sleep, power plan change, real disk
exhaustion or provider login is needed.

| Scenario | Evidence |
| --- | --- |
| Incompatible and damaged databases | `host_lifecycle` compares file bytes and WAL sidecars, rejects writes and checks preserved quarantine contents. `rebuilds_corrupt_index` exercises the disposable Sky cache separately. |
| Migration and durability | `single_backup_precedes_wal`, `backup_failure_blocks_wal_and_migration`, `flush_before_exit` and `history::tests` check the snapshot, WAL checkpoint and policy on concurrent and reused connections. |
| F10 and F11 | `persistence_service::review_upgrade` extends the real runner with V9999. It checks the pre-migration bytes, idempotent retries, forward-compatible writes, unknown data retention and rejection of an altered known checksum. |
| F12 | The same suite checks a zero-length WAL on flush and launches a separate process with an unusable temp directory. `history::tests` traces one header query on a clean 32 MiB database, tests torn WAL tails, and reads the last committed version. A future WAL snapshot is deferred until an actual read-only query. |
| F13 | Older host limits and cleanup recipes load missing fields from defaults. A zero cache budget cannot be saved. |
| F14 | Injected atomic replacement failures exercise writes, undo, the serial outbox, Forge and Canvas. Additional cases cover a Sky journal notification, a Git step and a validation subprocess. A page limit on a disposable database forces real `SQLITE_FULL` during requeue. Check that ownership survives and a retry completes without charging another attempt or asking for repair. |
| F15 and F16 | Vary reported space on one volume and cancel the waiting pulsations. A SQLite trace stops admission at the usage insert while another writer holds the database. The UI must return before that writer releases it. |
| F17 | Measure existing and rewritten Cargo caches as whole directories, preserve leased roots and unmanaged files, and evict inactive raw terminal streams while keeping the event sequence and messages. |
| F18 | Paused Tokio time advances by two hours in the Cargo, Canvas, CLI contract, Git commit and remote deadlines. Each deadline must still consume the full awake budget. The short Git status probe retains its wall-clock bound. |
| Awake budgets | `awake::tests` and `watchdog_excludes_sleep` advance a paused Tokio clock and capture power request transitions. |
| Closing the app | `host::close::tests` exercises default keys, countdown and cancellation. `checkpoint_survives_restart` reopens a persisted waiting checkpoint. These state tests do not assess rendering. |
| F19 and F20 | `toolbox::approval::tests::f19_*` checks that the first window close counts executions and leaves the approval reply live through Back. Only shutdown refuses both outstanding and late questions. `f20_back_wakes_the_registered_scheduler_immediately` observes the registered waiter before the fallback timer can run. |
| Sky shutdown | `shutdown_releases_the_last_sky_owner_before_returning` checks the final owner on a current-thread runtime. `project_deletion_preserves_canvas_until_acceptance_and_waits_for_running_jobs` covers shutdown with a project on a multithreaded runtime. |
| Volume pressure | `host::disk::tests` and `host_lifecycle` inject volume samples and native error codes, exercise grouped recovery and reopen the last-three-run forecast. |
| Retention and cleanup | `host::cleanup::tests` checks ownership, edits, active cache leases, eviction order, history offers, command approval and on-demand build measurements. |

```powershell
$env:NEXTEST_TEST_THREADS = '4'
cargo nt --profile strict -E '(binary_id(ikore-test-support::integration_large) & test(/^host_lifecycle::/)) | test(history::tests) | test(sqlite_runtime_tests) | test(rebuilds_corrupt_index) | test(backup_before_upgrade) | test(awake::tests) | test(agent_timeout::tests) | test(host::disk::) | test(host::close::) | test(host::cleanup::)'
```

Run the full tier and workspace doctests for migration or process changes.

Run the disk and awake deadline regressions with `cargo nt --profile strict --no-fail-fast -E 'test(f14_) | test(f15_) | test(f16_) | test(f17_) | test(f18_)'`.


## Feature 28 private CLI launches and host commands

Run `cargo nt --profile strict -E '(binary_id(ikore-test-support::integration_large) & test(/^host_toolbox::/)) | test(host_tools::) | test(process_tree::) | test(isolation::) | test(toolbox::) | test(toolbox_has_its_own_admission) | test(host_safety_interruptions) | test(full_mode_uses_the_host_queue)'` for the focused regressions. The full Windows tier and workspace doctests remain the publication gates.

- `isolated_home_and_hooks` runs a positive control per backend with a fake login and planted hooks, servers and plugins. It checks that a child can still read the login, the original bytes survive and no copy appears. The child interprets the actual launch settings. This models the CLI contract without executing untrusted configuration. `f6_primary_keeps_login_locators_and_per_run_configuration` and `f8_agy_keeps_login_and_isolates_gemini_dir` cover each adapter's environment and flags. Only extra accounts use `cli-accounts/<UUID>/<backend>`. A per-run lock protects temporary files.
- `official_adapters_capture_and_resume_the_exact_native_session` requires the simulated Claude CLI to persist the manual session and reopen it using the supplied ID. Pipeline turns still disable persistence. `f9_approval_does_not_hold_command_permits` verifies that two concurrent approval prompts leave capacity for an approved command.
- The ignored `terminals::primary_cli_status_only` needs explicit permission. It uses discovery and prints readiness only. It skips Antigravity because its auth check uses print mode. Without an auth probe, Gemini's login remains unverified.
- The Git fixture imports two synthetic snapshots into a temporary bare repository and pulls over the file transport. It checks the command text, source commit and refusal. A separate fixture places a fake Git binary in the working directory. The offline Cargo fixture counts actual build script executions across two independent test launches.
- Windows Job Object tests query the kernel's limits before resuming the initial thread. A pipe handshake separates two waves of short-lived processes and the test waits for zero active processes. A pure counter test checks the production threshold of 40 per second for two five-second samples.
- The MCP duplex test exercises the execution token, tool listing, argument validation and read-only Git access when Sky has no available slots. The host queue test advances the Tokio clock through a deadline and drops a queued request. Write admission is measured separately with `f28_bench m4-host` in release mode. The calibration and manual CLI observations live in [quality](../quality/README.md).
- CLI and build processes accept the five whitelisted proxy and CA settings. The application defaults use the same variable names with an `IKORE_` prefix. An inherited proxy has priority. The two bypass lists are combined.

## Feature 28 file mediation and authorship

### Post-delivery queue regression tests

Run `cargo nt --profile strict --no-fail-fast -E 'test(review_queue::) | test(review_runs::) | test(f2_app_branch_commit) | test(=formatter_all_or_none)'`.

| Failure | Observable result |
|---|---|
| F1 | A changed checkout parks the accepted publication. Retry publishes the original bytes once, including the final integration, or preserves a divergent file. A released writer ends with a reason. Recovery and another project's claim succeed during a stopped operation and after archival. |
| F2 | A queued stage and a writing automation step expose Retry or Resume. Startup notices a changed ref. A local Git commit on a new branch parks another deferred writer before its scheduled time. |
| F3 | Editing an owned file after a commit records the developer and rejects a stale second save. |
| F4 | SQLite statement tracing bounds one scheduler cycle behind a ticket. Cancelling the waiter permits the next write, cleanup and deletion. An unsuccessful formatter leaves no ticket. |
| F5 | A custom run retains reservations while waiting for a decision and through recovery. Completion and cancellation clear owners, tickets, command reservations and checkout pins together. |

Run `cargo nt --profile strict --no-fail-fast -E '(binary_id(ikore-test-support::integration_large) & test(/^mediated_writes::/)) | test(mediated_writes::) | test(bridge_read_write) | test(last_edit_wins) | test(sqlite_runtime_tests::) | test(running_legacy_instance) | test(orchestration::serial_tests::) | test(orchestration::cleanup::tests::) | test(project_deletion::tests::) | test(host::cleanup::tests::) | (binary_id(ikore-test-support::integration_large) & test(/^host_lifecycle::/))'` for the focused tests. Use the full tier and doctests before publication. All files and databases live in disposable directories.

| Risk | Evidence |
| --- | --- |
| Torn or stale edits | `reader_sees_whole_versions` uses a competing reader. `receipt_is_bound`, `stale_version`, `retry_rechecks` and `bridge_read_write` exercise the host receipt, scopes and final byte comparison. |
| Windows sharing and paths | `extended_paths`, `hard_link_keeps_permissions`, `replace_read_only`, `windows_handle_retry` and `windows_busy_message` exercise real files. The retry budget tests inject the wait function. |
| Lost ownership | `waiting_order`, `pause_on_cycle`, `checkpoint_keeps_owner`, `release_needs_current_diff` and `revoked_writer` exercise durable leases, FIFO fairness, the developer decision and fencing. `formatter_all_or_none` runs a local fixture only after checking the full target set. |
| Wrong author or unsafe undo | `developer_save_contributes_to_the_running_diff`, `alternating_authors`, `last_edit_wins`, `undo_checks_again` and `unverified_command_never_deletes_a_file` check exact line attribution and refusal to roll back uncertain changes. `deletion_lists_owners` tests the guard before quarantine. |
| Existing pipelines | The serial recovery fixture checks the durable publication record after two restarts. The Forge, Canvas and Sky suites exercise the existing outboxes, validation and checkout journal. |

A read receipt binds the host's original bytes to one project, execution, writer and path. A new caller supplies the agent identity from the host and the complete footprint of a rewriting command. The command remains an external process. Its own writes are outside the host rename protocol. The final content check narrows the race with external editors, but an external writer can still land between the comparison and the filesystem operation. The state tests do not check the rendered dialogs.

## Feature 28 workspace events and Git

Run `cargo nt --profile strict --no-fail-fast -E '(binary_id(ikore-test-support::integration_large) & test(/^git_host::/)) | test(git_tool::) | test(workspace_watcher) | test(f21_) | test(sky_host::branch::tests::) | test(sky_host::head_watcher::tests::) | test(a_branch_switch_revokes_tokens_of_that_branch_and_keeps_other_branches)'` in disposable repositories. Include the full Windows tier and workspace doctests for publication.

| Risk | Evidence |
| --- | --- |
| Event storms and duplicate notifications | `first_batch`, `fixed_cadence` and `overflow_boundary` use injected millisecond values. `checkout_burst` sends 8,000 simulated changes and checks a fresh HEAD, index digest, owned file and writer state. `cargo_build_noise` injects build paths under target. `self_write_is_exact` compares the published bytes with an external edit. |
| F21 native overflow | `f21_physical_checkout_overflow_parks_a_pending_writer` holds one delivery while a local Git checkout changes one tracked file and four threads create 6,000 files. The native watcher must overflow and the production maintenance sink must rescan before the runtime snapshot exposes a retryable `base_changed` decision. Retry must claim the pending Test stage. |
| F21 build noise and same-branch updates | `f21_native_build_events_never_reach_the_sink` brackets 512 generated files under `target/debug/deps` with two observed writes outside it. `f21_same_branch_advance_is_visible_to_the_panel` changes a fixture ref and calls the maintenance overflow handler directly to check the same decision and retry path. |
| Watcher recovery | `third_failure`, `backoff_ceiling` and `stable_reset` cover the restart window. `moved_root` exercises a directory move on Windows. |
| Contention | `status_budget` uses paused Tokio time. `cache_identity`, `cache_capacity`, `lock_messages`, `ref_changed` and `write_backoff` test identity, eviction and selective retries. `persistent_lock` and `project_deletion_preserves_git_lock` check that the lock survives. |
| Ordering and cancellation | `focused_first` queues six background operations. `age_after_fifteen`, `automation_priority_is_scoped_to_the_pipeline`, `independent_projects`, `optional_reads_bypass` and `timeout_keeps_slot` check promotion, priority scope, independent queues, non-locking reads and a simulated delayed exit. |
| Stale confirmation and branch changes | `changed_undo`, `changed_release`, `commit_ownership`, `operation_blocks_writers`, `pipeline_commit_requires_developer_branch_switch` and `durable_owner_blocks_switch_even_without_a_running_job` cover edits, operation markers and outstanding ownership. The Sky integration tests use local Git repositories to check cancellation, checkpoint retry, branch tokens and app commits. |

`workspace_watcher_write_close_preserves_the_batched_modification` reproduces the Linux modify and close-write sequence on every platform. The native watcher test requires a modified event while ignoring read access. Run `cargo clippy -p ikore-test-support --features sky-baseline --all-targets --locked -- -D warnings` to check that the lock test can pause time without feature unification from other workspace tests.

The automation test `host_tool_commit_and_push_pipeline_runs_in_automation_lane_and_links_git_operation` exercises two stacked commits. It checks each branch request, verifies that automation left the checkout alone, simulates the developer's switch, resumes the interrupted step and verifies both commit ancestry and the remote tip in a local bare repository.

The lock matcher and backoff follow the MIT-licensed Orca implementation. The license and source revision are in [locks.rs](../crates/ikore-core/src/git_tool/locks.rs). A retry probes the file again. No test asks the host to remove it.

## Feature 28 runtime checks across sublayers 3A–3E

See [runtime evidence](../quality/f28-3a-3e-runtime-2026-12-20.md) and [offline limits](../quality/f28-3a-3e-limits-2026-12-20.md). Use an isolated checkout fixture and a temporary database. Never run these migrations on a developer profile. An ordinary test uses local CLI fixtures and loopback services only.

- Reproduce I59 with `cargo nextest run --locked --workspace --test integration_large --profile strict -E 'test(quota_fallback_in_code_and_test_)'`. Check the process arguments and account directory, attempt generations and reservations, then both files delivered. The OpenCode author resumes. The Claude author uses a fresh repairer. Both recover from the simulated quota through an approved, fresh Gemini repairer.
- Exercise delivery with `f28_pipeline_calls_e2e`, `f28_pipeline_files_e2e`, `f28_pipeline_schedule_e2e` and `f28_default_pipelines_e2e`. The external stdio fixture is reached through the authenticated host bridge on Windows. An unexpected destination is denied before launch. Path C tool results are scoped to their originating turn. A waiting call requires a resumable native session.
- To test a private typed consultation (N72), run `cargo nextest run --locked --workspace --lib --test integration_large --profile strict -E 'test(n72_)'`. Authorize a target with `permissions.consultAgents` and declare the response in `artifactTypes`. The caller ends its turn with, for example, `CALL {"agent":"specialist","artifact":"risk","question":"Is the risk low?"}`. The host starts only the target in a separate execution with no tools, validates the artifact and returns it to the original session. No ordinary exporter or graph edge participates in that round trip.
- In the core library, select `test(pipeline_schedules::) | test(pipeline_calls::) | test(pipeline_engine::) | test(external_mcp_) | test(star_repair::)`. These tests cover replay, lost responses, isolation, precheck revocation, admission and termination under contention, and conflict retention across correction rounds.
- For migration V114 use `f28_create_feature_stories_upgrade`. For boundary measurements use `--lib --test integration_large --profile strict --success-output immediate -E 'test(q49_)'` with one nextest worker. Record sizes and elapsed times separately. Bench ledgers use distinct rehearsal and measured identities. The Q49 selectors cover incomplete reservations, attributed receipts and recovery without an external call. Provider work requires separate authorization.

## Feature 28 repository pipelines and the return loop

Run `cargo nt --profile strict --no-fail-fast -E 'test(pipeline_files::) | test(pipeline_engine::) | test(pipeline_edits::) | test(pipeline_generics::) | test(pipeline_legacy::) | test(pipeline_loops::) | (binary_id(ikore-test-support::integration_large) & test(/^f28_pipeline_files_e2e::/)) | (binary_id(ikore-test-support::integration_large) & test(/^f28_pipeline_loop_e2e::/)) | (binary_id(ikore-test-support::integration_large) & test(/^f28_layer3_upgrade::/))'` for the focused tests. The full Windows tier and workspace doctests remain the publication gates.

- The end-to-end files run the supervisor's automation lane with the official CLIs played by `cli_fixture` on PATH. An agent's instructions pick the fixture's answer with `pipeline-step-fixture:<kind>`. The loop kinds (`loop-artifact`, `loop-author`, `loop-reviewer`, `loop-fix`) answer differently once the prompt carries `## Your previous attempt was sent back`, which is how the host's excerpt reaches a return round.
- `checker` is another copy of `cli_fixture`. As a repository check command it passes only when `src/fixed.txt` exists in the workspace and otherwise prints a failing cargo-style test report. The test approves it for the project first, as the developer would (`N100`).
- `weakener` is another `cli_fixture` copy that rewrites `tests/check.txt` when run as a repository command. `loop-fix-indirect` runs it through the toolbox on its round, so the protected test changes outside the bridge's write tool; the host must fail the round, put the original back and keep the round's version under the app data's `pipeline-loops/`.
- `loop-fix` talks to the host toolbox over the real bridge. On its first round it tries to rewrite a protected test, which the bridge refuses and records; the round then fails even though the check would pass, and the protected file keeps its bytes.
- An author on a reviewer's round may add `CONTEST <finding id>: <evidence>` lines after its answer. The host strips them before the artifact is checked, and when every blocking finding of the next rejection is contested the execution pauses for the developer instead of spending a round (`N299`).
- CLI failure reactions (`N41`) are unit tests on `TerminalError` values: quota waits for its reset (`pipeline_node_waits.not_before`), a crash retries once, and a full context, an expired login or a spent time limit pause for the developer. No test calls a real model.
- `definition_folder_is_recognised_by_any_spelling` uses the volume's 8.3 short names when they exist; on a volume without them it checks only case and separators.
- In the default `Implementação` pipeline the return rounds are paid by the stage plan's loop reserve (`StageBudgetV1.loopReserve`, F28-Q57). `f28_implementation_loop` makes the implementer and every repair keep a bug the host check rejects and expects two rounds from the reserve, no extra-pool reservation, and a parked stage with `loop_exhausted` that still offers Retry. The budget unit tests check that a plan without the reserve keeps its canonical bytes, so plans frozen before it keep their hash and their single correction.

## Feature 28 pipeline checkpoints

Run `cargo nt --profile strict --no-fail-fast -E 'test(pipeline_checkpoints::) | test(pipeline_visualizer::) | test(/a_checkpoint_waits_for_the_developer/)'` for the focused tests.

- A checkpoint is written in the transaction that records the agent's delivery. `a_pending_checkpoint_survives_the_app_dying_and_the_first_answer_wins` opens a second service on the same data, as a new process after a kill would, and makes two threads answer at once: exactly one answer is applied.
- Reminders use an injected clock: one at 30 minutes and one at 4 hours, never more, also after a restart. The text counts the files the execution holds and the executions waiting for them.
- The Visualizer is a real CLI process in `a_checkpoint_waits_for_the_developer_and_its_visualizer_never_holds_it`: `cli_fixture` answers the Visualizer prompt with an agent-written tree. The unit tests feed invalid, tampered and late trees straight to `finish_checkpoint_visualizer`.

## Feature 28 linked pipelines, actions and schedules

Run `cargo nt --profile strict --no-fail-fast -E 'test(pipeline_schedules::) | test(pipeline_actions::) | test(pipeline_calls::) | test(sky_matrix::) | binary(f28_pipeline_schedule_e2e) | binary(f28_pipeline_actions_e2e) | binary(f28_pipeline_calls_e2e)'` for the focused tests.

- Every end-to-end test of this group copies `cli_fixture` under the name of every CLI the host may look for (`codex`, `claude`, `gemini`, `opencode`, `agy`, plus `gh`, `checker` where used) to the front of `PATH`. A name left out lets the host find the CLI installed on the machine: the run then waits on it (about 50 s per run) or reaches a real account.
- Schedules use a manual clock. The unit tests cover a time the clock skips (New York, 14 March 2027), a time that happens twice, the days filter, the tolerance, the single "missed" line after days closed, two services ticking at once, and the zone kept from the first time the schedule was seen. `f28_pipeline_schedule_e2e` runs the precheck as `checker` and the lane's start-up pass after an occurrence was taken but not started.
- Action nodes run real Git on a temporary repository, with a local bare remote for the push. The two commit tests have the author write through the toolbox bridge, so they run on Windows only, like the 3A and 3B bridge tests; the pull request and checks tests run on Linux too. The pre-commit hook is a shell script, so it needs Git's `sh` (Git for Windows on Windows) and `git hook run` (Git 2.36 or newer). `cli_fixture` plays `gh`: the checks it reports come one line at a time from `.git/fixture-gh-checks` (a JSON array, `RATE_LIMIT`, or `NO_CHECKS` for `gh`'s own "no checks reported" error), and each call is written to `.git/fixture-gh-calls`.
- Linked pipelines use `opencode` for the agents that call, because only a CLI that resumes its session may call and wait; the `call-helper` fixture fails if its answered run does not get `--session` back. The test of three callers sets a project limit of three CLIs, so the called pipeline can only run if the callers gave their slots back.

## Feature 28 default pipelines

Run `cargo nt --profile strict --no-fail-fast -E 'test(pipeline_defaults::) | test(star_repair::) | test(sky_chart::) | test(notes_pipeline_tests::) | binary(f28_default_pipelines_e2e) | binary(f28_default_pipelines_upgrade)'` for the focused tests.

- The unit tests of `star-repair` and `sky-chart` build a real Observatory and Sky index in a temporary folder and play the agent's Sky tool calls themselves, through the same Sky step every round of the agent shares. They register a Sky app with no embedding provider (`install_sky_app_for_tests`), so no test reaches a model server.
- Sky queues the stale Stars in its writer's transaction; the lane starts the rounds every 5 s, only with the checkout on the queued branch (a folder outside Git is on `HEAD`) and no pulsation running. Unit tests call `kick_star_repairs` for that pass, which also resumes an interrupted default and sends a paused one back to its queue.
- `f28_default_pipelines_e2e` runs on Windows only, like the other Sky custom-agent tests. A Sky the engine does not use writes the index before the change; the engine's own Sky then reads the changed checkout, so Sky's `stars.stale` event goes through the writer as it does in the app. `cli_fixture` plays the Star Repairer and the Sky Charter over Path C (one tool call, then the final answer) and counts each call in `default-pipelines.calls` next to itself, so the chart without consent is proven to reach no CLI.
- `f28_default_pipelines_upgrade` migrates a database to V105 with the four Feature 27 templates seeded as the old app seeded them, three of them active, a finished run and a pending note event, then opens it with the current app.
- The Notes tests drive the Notes runtime with a scripted gateway: the default `Notes` pipeline is the runtime, so they count the Scribe's calls directly. `NoteReady` reaches repository pipelines only; the Feature 27 outbox (`V79`) has a `CHECK` on its four events, and Layer 3 migrations never change an existing table.

## Feature 28 project charge

Run `cargo nt --profile strict --no-fail-fast -E 'test(project_charge::) | test(project_portrait::) | test(architecture_graph::) | binary(f28_default_pipelines_e2e)'` for the focused tests.

- The charge tests build a Git repository with two Regions (one without a Constellation), index it with a Sky app that has no embedding provider, and play the Sky Charter's tool calls themselves; each batch is one claim of the `builtin:sky-chart` execution. `advance_project_charge` is the lane's step; a test calls it as the lane would.
- Layer 3 is a claim of `builtin:sky-summary`: the test inspects each module's `Purpose` and sets it through Sky's tools. Layer 4 is a claim of `builtin:architecture-portrait`: the test answers as the Teodolito with the portrait's JSON and calls the host's verdict, which writes the `hub`.
- The commit of each layer is real Git on the temporary repository: the tests read `git rev-list --count`, the files of each commit (only `observatory/`) and its author.
- A reopened app is a second `PersistenceService` on the same data folder; the charge goes on from its next batch.
- `the_charge_samples_waits_for_the_developer_then_commits_the_four_layers` (Windows) runs the same flow through the lane with `cli_fixture` as the Sky Charter, the summarizer and the Teodolito.
- The portrait tests (`project_portrait::tests`) build a Cargo workspace with three crates and a Python folder, run the brownfield map and the import resolution the way the scheduler does, and start a charge already in layer 4. They cover the facts (a part without a graph is "not measured"), a wrong count sent back through the loop, the map in the `hub`, the bands, the limit, the order, the refusal that waits for new evidence, and that only an accepted proposal reaches the rules, Sky and the Forge's M6.
- `architecture_graph::tests` count facts on a graph built by hand, without a database.
- The rule engine tests (`architecture_rules::tests`) commit by hand in a Cargo workspace, tell the brownfield map which file changed (`record_workspace_change`, as the workspace watcher does) and run `check_architecture` as the lane would. They cover the card for a change by hand, its fix, an expired exception, the close inside and beyond an approved break, "Update the portrait" and "Portrait this part" at exactly 100%, and a portrait outside a charge committed by the lane's pass.
- The measurements with real models (BB1 to BB3) run through the ledger of `f28_bench::consumption`; `f28_bench::bb1` holds the written rules of this repository as the reference. Their tests and `bb1_rehearsal_runs_one_ledger_cell_of_the_charge_offline` run offline; no default test calls a model.
- `f28_architecture_close_e2e` runs a composed pulsation to its Integrator with an accepted rule the delivery breaks, and reads the finding in the reviewer's prompt. The workspace needs `observatory/sky.toml`, or Sky indexes no symbol and the graph is empty.

## Feature 28 "Create feature" (Forge pipeline)

Run `cargo nt --profile strict --no-fail-fast -E 'test(forge_creation::) | test(recommended_option_comes_first) | test(multi_task_dependency_cycle) | test(plan_review_) | test(create_feature_contract_) | binary(f28_create_feature_e2e) | binary(f28_create_feature_upgrade) | binary(f28_create_feature_prumo_upgrade) | binary(f28_default_pipelines_upgrade)'` for the focused regressions. The full Windows tier and workspace doctests remain the publication gates.

- [3F cut 3](../quality/f28-3f-create-feature-r3-2026-12-19.md) adds `forge_creation::tests::story_tests` for story and success links, verbatim human input, partial correction at a named revision, concurrent replay, the approved integration checkpoint, the published note, UUID bindings in the actual Specification input, and V3/V4 batch budgets. The tests check the direct dispatch and start APIs during a publication conflict. `f28_create_feature_stories_upgrade` interrupts the populated V111 upgrade and reopens it twice. The corrective worker test in `f28_create_feature_e2e` skips Amber, reaches Compass and Prumo, reopens at review, and checks both revision files.
- `forge_creation::tests` uses an injected `TestClock` (zero sleeps or manual timestamp overrides) to verify the 6-step journey, 3-question cap and recommended-first ordering, `sources`/`assumptions`/principles (`I1`) validation, multi-task Kahn cycle detection and `N218` loop exhaustion recovery, Prumo's independent plan review (`PlanReviewV1`, `I9` 5–10 checklist + 3 fixed `N309` questions, `ReviewerReturnsToAuthor` loop, `"Proceed with warnings"` refusing to bypass host `I5` criticals, flagged `I9` checklist items blocking approval, `"Ask for another plan"` `N121` card-note digest deduplication while preserving Plan v1 intact, and bad-plan qualification across vague criterion / out-of-scope task / over-budget batch / greenfield without foundation plus valid control), deferred dependency commits and human-link preservation, `forge_project_settings` wave limit and exact ICE tie-breaking, crash recovery and concurrent `finish_feature_creation` / `reconcile_pending_feature_creations`, `ImplementNow` through `start.rs`, zero-agent dependency-only `"Mudar"`, Companion note links, budget pause coordination with checkpoints and `resume_pipeline_execution`, `EditAndApprove` validation, head-of-line outbox starvation prevention, and a 63-feature / 433-task graph scale fixture.
- `f28_create_feature_e2e` drives the real production automation lane (`run_job_worker_until` + `TerminalService` + `cli_fixture`) through the 6 steps with reopen survival, Compass contract return loops, Prumo's independent session rejecting a greenfield plan without foundation and returning to Compass (including `LoopExhausted` + `"Proceed with warnings"` and `"Ask for another plan"` re-entering Prumo), automatic `FeatureApproved` listener dispatch after disk publication, and (on Windows, where the Sky MCP named-pipe bridge runs) live Sky MCP read-only grants and cross-round budget exhaustion for Amber, Compass, Prumo (3 read-only queries shared across rounds), and Sextant (`I76`).
- `f28_create_feature_upgrade` builds a populated `V109` database (Forge features, revisions, human dependencies, pipeline executions), upgrades additively to `V110`, verifies reopen idempotency, and tests rollback and reapplication after an interrupted migration transaction.
- `f28_create_feature_prumo_upgrade` builds a populated `V110` database containing an in-flight 3-agent creation (legacy `models_json` without `prumo`), upgrades additively to `V111`, verifies backward-compatible model deserialization, `"Mudar"` preserving the frozen 3-agent graph, reopen idempotency, and rollback/reapplication after an interrupted migration transaction.

### Architecture in Create feature (F28 3F cut 4)

[Cut 4](../quality/f28-3f-create-feature-r4-2026-12-19.md) combines the 3G rule engine with the four Forge roles. Run the tests from the repository root with a single Cargo build at a time. On Windows use the regular workspace target and four test threads.

```powershell
$env:NEXTEST_TEST_THREADS = '4'
$f = 'test(forge_creation::) | test(forge::tests::) | test(/^f28_create_feature/) | test(approve_feature) | test(apply_approval_is_idempotent) | test(triage_analysis_never_recreates_tasks) | test(f28_bench::forge::) | test(architecture_rules::tests::) | test(architecture_graph::tests::) | test(project_portrait::tests::) | test(preflight) | test(legacy_finding)'
cargo nextest list --locked --workspace --lib --test integration_large -E $f
cargo nextest run --locked --workspace --lib --test integration_large --profile strict --no-fail-fast -E $f
```

- `forge_creation::tests::architecture_tests` builds temporary checkouts with accepted rules, only Stars, or no indexing permission. It uses a manual clock, the production graph, real project databases, two writers racing at a barrier, interrupted turns, an interrupted Sky publication and a new service instance to verify recovery.
- `f28_create_feature_e2e` drives the subprocess fixture. The no-Sky control supplies a marker in a package name, verifies its arrival, echoes it on stderr and in an invalid answer, then scans application data and notes after reopening. The Windows BB3 control uses a disposable ledger and checks both paths to approval.
- `f28_create_feature_stories_upgrade` also tests V112 to V113. Check that the interrupted upgrade leaves the populated older journey valid and no fake architecture.
- `f28_bench::forge::tests` rehearses [Forge and BB2](../quality/f28-3f-bb2-protocol-2026-12-19.md) and [BB3](../quality/f28-3f-bb3-protocol-2026-12-19.md). These tests exercise local accounting, resumption, pairing and scoring. Neither this filter nor the full suite authorizes a provider call.

### Claude series on one profile (`F28-Q117`)

`f28_bench live-claude <probe|forge|bb1|status|redo>` (`live_claude.rs`,
`claude_shim.rs`) measures 54 cells with `claude-haiku-5-5` at `medium` for every
role: 51 Forge, BB2 and BB3 cells and 3 BB1 cells. `forge` and `bb1` run one cell
and stop; `--only <id prefix>` chooses it. `redo --cell <id> --reason <text>` puts
a failed cell back.

- A copy of the binary runs as `claude` in front of `PATH`. It refuses another
  model or effort and records the arguments, the names of the session variables it received,
  the observed models, the usage by type and the plan windows. It records no
  prompt or answer.
- The allowance (`target/f28-live-bench/claude-allowance.json`) reserves a cell's
  ceiling before its first call, so an interrupted cell keeps it. A new cell does
  not start when the last reading puts the five-hour window at 80% or the weekly
  window at 90%, or when paid extra usage is on. The diaries are per candidate;
  the Codex diaries are never written.
- One run at a time holds the state folder. An interrupted attempt gets its
  receipt from its telemetry at the next start. A model divergence, or a base A or
  B cell that never reached the Sky over MCP, halts the series until a `redo`.
  After a new commit, name the candidate with `--candidate`.
- Build the single-profile runner with
  `cargo build --locked -p ikore-test-support --features bench-overrides --bin f28_bench`.
  The default binary rejects a single-profile run before opening its state or
  starting a CLI. Status remains available. The desktop never sets the override.
- Run the offline rehearsal with
  `cargo test --locked -p ikore-test-support --features bench-overrides --test integration_large f28_bench_claude_rehearsal::`.
  The child process searches the fixture directory first for every built-in
  CLI. This keeps the initial discovery probes off installed provider tools.
  The test checks medium effort for all roles, session isolation, receipts
  and resumption. The default suite checks refusal without the feature.

### Opt-in bounded live benchmark runner, Codex provenance, and passive telemetry

The opt-in binary `f28_bench` (`crates/ikore-test-support/src/bin/f28_bench.rs`) exposes `live-q49`, `live-bb1 [--max-cells N]`, and `live-forge [--max-cells N]` for explicitly authorized real-model measurements (`live_codex.rs`, `live_forge.rs`, `telemetry.rs`). Default workspace test runs (`cargo nextest`, `scripts/test-tier.ps1`) never invoke any real CLI or provider.

- **Offline unit coverage (strict, 0 provider calls):**
  - `f28_bench::live_codex::tests`: `GlobalAllowance` conservative accounting, `Bb1PollStop` fail-fast on terminal batch failures, and `rewrite_codex_shim_args` (`--no-subagents` kept on fresh `codex exec`, omitted on `codex exec resume`, unauthorized model rejected).
  - `f28_bench::live_forge::tests`: exact 111-cell plan enumeration, lock contention refusal, resume without duplication, filtered execution (`execute_bounded_filtered` keeping unbuilt historical cuts `R1`–`R3` `Pending`), missing BB3 delivery invalidation, and greenfield allowlist path safety.
  - `f28_bench::telemetry::tests`: overlap-safe interval deduplication (`summarize_evidence_repetition`), cross-request artifact sharing (`summarize_cross_request_sharing`), passive Codex rollout parsing (`inspect_codex_rollout_passive`), and real SQLite `V97`/`V110`/`V113` passive extraction (`collect_passive_trial_telemetry`) verifying zero raw prompt or artifact text leakage.
- **Codex model provenance regressions (`ikore-terminal`):**
  - `codex_primary_account_resolves_sessions_root_and_extra_account_stays_strictly_isolated` and `codex_primary_account_provenance_rejects_unverified_edge_cases_and_accepts_correlated_turn` prove primary-account rollout root resolution without weakening identity checks or falling back from extra accounts.
  - `codex_transient_run_verifies_model_without_persisting_session_id` proves zero-retention `transient` Codex runs verify `codex_turn_context` in memory while keeping `native_session_id == NULL` and zero persisted stream events in SQLite.

## Feature 28 Layer 4A common shell, themes, motion, and visual QA

Run `cargo nextest run --locked --workspace -E 'package(ikore-ui)' --retries 0` for the UI suite, including `shell_v4_tests`, `command_palette`, `motion`, `theme`, `projects_sidebar`, `work_panel`, and `shell_commands`.

- **Offline Visual QA Driver ([scripts/capture-ui-visual.ps1](../scripts/capture-ui-visual.ps1))**: Launches a compiled `ikore.exe` against a disposable `IKORE_DATA_DIR` with env-gated offline scenarios (`4a-shell`, `4a-learning`, `4a-palette`, `4a-collapsed`, `4a-home`), zero external LLM/provider calls, and Per-Monitor DPI-aware Win32 window capture across all 4 quadrants (`dark-normal`, `dark-reduced`, `light-normal`, `light-reduced`) and target sizes (`1440x900`, `1280x800`). Pass `-PrototypeHtml <path>` to capture matching Dark/Light headless browser reference PNGs alongside the GPUI captures.
- **`ADR-039` Single-Page Shell Benchmark (`shell-single-page`)**: Run `scripts/benchmark-ui-latency.ps1 -BinaryPath target/release/ikore.exe -Scenario shell-single-page -OutputPath target/stage6/ui-latency-4a.json` alongside `-Scenario idle` to compare frame callback latency (`P50`/`P95`/`P99`) and process memory against the monitor's native refresh baseline on the same run.
- Evidence record: [Feature 28 Sublayer 4A validation](../quality/f28-4a-validation-2026-12-21.md).

## Feature 28 Layer 4B unified Pipelines screen, editor, Skills Chest, and F28-Q56/Q58

Run `cargo nextest run --locked --workspace -E 'package(ikore-ui) and (test(pipelines_v4) or test(agents_strings_are_english) or test(ui_source_contains_no_unapproved_portuguese_literals))' --retries 0`, `cargo nextest run --locked --workspace --test integration_large --profile strict -E 'test(/^f28_edit_and_approve::/)'`, and `cargo nextest run --locked --workspace --test integration_large --profile strict -E 'test(/^f28_4b_usage_proof::/)'` for focused 4B regressions.

- **`Pipelines` on a real core (`pipelines_v4_core_tests`)**: Opens the screen on a real `AppCore` in a temporary folder, with no provider: the canvas shows the stages of the pulsations, the pipeline files and the links the project has; a clicked drawing opens itself; `+ Pipeline` and `+ Agent` write a file the registry accepts; two runs take two cases while the file stays the same; and the core keeps the session of every screen and every panel tab. Add a case here when a screen shows something a fixture could invent.
- **Canvas geometry (`pipelines_v4::world`)**: Checks the camera, the flights, the placement of blocks, links and labels, and that no label sits on a block or on another label.
- **Unified `Pipelines` UI suite (`pipelines_v4`, `pipelines_v4_tests`)**: Covers `N303`/`R146` icon thumbnails (zero status inside thumbnails `R2`), drag-snap-swap grid layout (`R3`) and local-only coordinate persistence (`N182`), 2-level zoom flight (`N175`) + `Esc` zoom-out + architecture drawings on the same grid (`N184`), 3-level agent blocks (`N161`), `WillRunInParallel` vs `MayRunInParallel` + `round X of Y` (`N220`), write-scope overlap blocking, multiline UTF-8 `Instructions` editor + non-truncating byte-limit validation + draft preservation across accumulated tabs (`N174`), personal local Skills Chest CRUD + Undo + independence from inserted copies, simultaneous `Terminals` tab + bottom dock filtering (`N164`), per-owner `Resources` tab without a summed grand total (`N119`, `I39`, `UF7`), `F28-Q56` `WouldReformat` confirmation, and `F28-Q58` staged edit-and-approve flow.
- **Layer 3 Offline Usage Proof (`crates/ikore-test-support/tests/integration_large/f28_4b_usage_proof.rs`)**: Boots the real `PersistenceService` + `TerminalService` + `cli_fixture` against a disposable workspace and isolated `data_dir` (zero real providers/credentials), executing a 3-stage pipeline (`analyst -> observer -> verifier`) across independent runs (`Case Report Alpha` / `Beta` / `Gamma`) to prove fixed `AgentBlockV1.instructions` delivery (once per invocation), visible context for non-hidden agents (`observer`) vs hidden initial input (`hiddenFrom: [verifier]`), authorized `triage_summary` artifact handoff, zero cross-run leakage, zero Skills Chest leakage into CLI prompts or repo YAML, clean-profile execution after deleting the Skills Chest, `ResourceView` subscriber lifecycle (`I39`), `F28-Q56` `WouldReformat` preservation of hand-formatted YAML comments, and multiline UTF-8 persistence across service reopen.
- **A pipeline on its own and the menu of branches (`pipelines_v4_focus_tests`)**: Checks that a link says its name only under the pointer, that a pipeline in focus is alone on its canvas and neither the wheel nor a drag loses it or leaves it, and that the menu of branches finds a branch, names a new one, takes the keyboard and gives it back.
- **Edit and approve (`crates/ikore-test-support/tests/integration_large/f28_edit_and_approve.rs`)**: Drives a real pulsation with fake CLIs until a stage pauses, then approves the developer's version. The host runs its own checks on it, no model is called for that stage, and the run goes on to the next stages. The other cases refuse an edit without touching the pause, pause again when the base of the edit changed in the workspace, and prove that "One more round" calls the agent exactly once after the automatic rounds.
- **`ADR-039` 4B Scale Benchmark (`pipelines-v4-scale`)**: Run `scripts/benchmark-ui-latency.ps1 -BinaryPath target/release/ikore.exe -Scenario pipelines-v4-scale -WindowSize 1440x900 -OutputPath <abs-path>/ui-latency-4b-scale.json` (15 pipelines × 8 agents = 120 blocks + inter-pipeline arrows + animated zoom flights) alongside `-Scenario idle`.
- **Visual QA (`4B`)**: `scripts/capture-ui-visual.ps1` takes the `4a-*` scenarios above and `4b-overview`, `4b-inside`, `4b-agent-editor`, `4b-terminals`, `4b-resources`, `4b-edit-approve`, `4b-branch`, `4b-drawing`, `4b-empty`, `4b-run-form` and `4b-far`, a pipeline from as far as it may be seen. `4a-branches`, `4a-branch-switch`, `4a-usage` and `4a-notices` open the menus of the top line. The demonstration puts the core and its backends aside, so it reads and writes nothing. `-Scenarios 4b-project -Workspace <folder>` opens a real folder with the real core in a disposable data folder: use it for every change of this screen, because a demonstration hides what the core refuses. `-PointerAt x,y` rests the pointer on a pixel of the capture, for cards and tooltips. Call the script with `powershell -Command "& ..."` when a parameter takes a list.
- **Looking at it by hand**: `scripts/open-visual-demo.ps1` opens the release build on the same demonstration in its own data folder, and with `-Workspace <folder>` on a real one.
- Evidence records: [Feature 28 Sublayer 4B validation](../quality/f28-4b-validation-2026-12-21.md) and [the review and finish of 4A and 4B](../quality/f28-4a-4b-finish-2026-12-22.md).

## Feature 28 Layer 4C decisions, review, sounds and `ComponentTreeV1`

Run `cargo nextest run --locked --workspace -E 'test(needs_you) or test(checkpoint_review) or test(component_tree) or test(activity_events) or test(app_sound)' --retries 0` for focused 4C regressions.

- **The list (`orchestration::needs_you_tests`)**: Writes each wait on a real database and checks the order, the silent runs, the size of a review, a project that cannot be read, and that a wait of a run that ended waits for nobody.
- **The card (`needs_you::tests`)**: Drives the card by keyboard and pointer: the counter, `Ctrl+J`, questions, confirmations, the text not sent that comes back, `Enter` held down, and shortcuts of the screen under it. `debug_bounds` keeps the name of an element that left the screen, so assert on the state of the model that something is gone.
- **The review (`checkpoint_review::tests`)**: Checks who wrote each line, notes on a line and on a range, the batch that sends them, the size a file opens by itself, the presentation that arrives late without moving the page, and the visit that comes back to the exact place.
- **Both on a real core (`needs_you_core_tests`)**: A checkpoint of another project approved without leaving this one, an accepted quota wait, a batch of notes that reaches the agent, a batch of questions, the first answer that wins, and the presentation of the visualizer. No provider is called.
- **The eight components (`component_tree_tests`)**: Each one at the width of a page and at 400 px, all of them stacked, and the mark of a tree an agent wrote.
- **`ADR-039` 4C benchmark (`review-large-diff`)**: Run `scripts/benchmark-ui-latency.ps1 -BinaryPath target/release/ikore.exe -Scenario review-large-diff -OutputPath <abs-path>/ui-latency-4c-review.json` (a file of 4,000 changed lines with two authors, 60 files beside it, 20 entries in the list, scrolled on every frame while the card opens and closes) alongside `-Scenario idle`.
- **Visual QA (`4C`)**: `scripts/capture-ui-visual.ps1` takes `4c-needs`, `4c-needs-question`, `4c-needs-loop`, `4c-needs-confirm`, `4c-needs-write`, `4c-needs-architecture`, `4c-needs-empty`, `4c-review`, `4c-review-note`, `4c-review-large`, `4c-review-text`, `4c-review-closed`, `4c-components` and `4c-sounds`. `scripts/open-visual-demo.ps1 -Scenario demo-4c` opens the same demonstration to use by hand.
- Evidence record: [Feature 28 Sublayer 4C validation](../quality/f28-4c-validation-2026-12-22.md).

## Feature 28 Layer 4E Companion across projects and the Settings of `S13`

Run `cargo nextest run --locked --workspace -E 'test(companion) or test(settings_host) or test(shortcut)' --retries 0` for focused 4E regressions.

- **Scope and tools (`companion_reach`)**: The five layers on two projects (renamed agent, ambiguous name, excluded project), and the six read-only tools: no write to the database or the workspace, `not_recorded` for a step nobody kept, secrets removed from diffs, no credential and no other conversation.
- **Journey 7 (`cli_executor`)**: A CLI turn reads the run it was asked about through the fake CLI, answers, and keeps the link to what it read. No real model is called.
- **The tab and the floating chat (`companion_hub_tests`, `companion_dock`, `layout_tests`)**: Groups and filters, the bubble rules, a composer in one surface only, a decision that opens nothing, the shortcut with the same confirmation, and the provider notice read once.
- **Settings (`settings_host_tests`)**: The pages read and write the preferences of a real core in a temporary folder.
- **`ADR-039` 4E benchmark (`companion-scale`)**: Run `scripts/benchmark-ui-latency.ps1 -Scenario companion-scale -EnforceThresholds` on a release build: 118 conversations of 12 projects, the tab and two floating windows with replies on the way. The script measures `idle` first.
- **Latency rule**: P99 up to 16.67 ms and P95 at most 4 ms above the idle app of the same session (`scripts/lib/latency-verdict.ps1`, tested by `scripts/tests/latency-verdict-tests.ps1`).
- **Visual QA (`4E`)**: `scripts/capture-ui-visual.ps1 -Sublayer 4E` takes `4e-tab`, `4e-scope`, `4e-start`, `4e-search`, `4e-away`, `4e-float`, `4e-bubbles`, `4e-two`, `4e-minimized`, `4e-settings-companion`, `4e-settings-machine`, `4e-settings-runtime`, `4e-settings-permissions` and `4e-settings-shortcuts`. `scripts/open-visual-demo.ps1 -Scenario demo-4e` opens the demonstration to use by hand.
- Evidence record: [Feature 28 Sublayer 4E validation](../quality/f28-4e-validation-2026-12-23.md).

## Feature 28 Layer 4D2 `Pulsations`

Run `cargo nextest run --locked --workspace -E 'test(pulsations_v4) or test(pulse_history) or test(n72_a_typed)' --retries 0` for focused 4D2 regressions.

- **Reading (`pulse_history_tests`)**: On a real database: when each agent worked and what it waited for, a question between agents as a run that comes back, a pulsation rebuilt from its transitions, what a pulsation starts, and the limit of the window. `n72_a_typed_consultation_releases_the_only_slot_without_advancing_the_graph` reads the same history after a consultation of two agents played by the test CLI (`F28-Q74`).
- **The model (`pulsations_v4::tests`)**: Any moment rebuilt the same way, rounds that do not raise the pulse, what the window of time draws, the counted pattern of the grid, the search, and a way back for every way in.
- **The screen (`pulsations_v4_tests`)**: Going in and out by pointer and keys, one clock for the map, the trace, the history and the panel, a replay that starts no run, a branch filter that leaves the checkout alone, long names in small windows, and a new reading that moves nothing. The model rests with `settle()`; without it a test reads a flight.
- **`ADR-039` 4D2 benchmark (`pulsations-scale`)**: Run `scripts/benchmark-ui-latency.ps1 -Scenario pulsations-scale -EnforceThresholds -Samples 320` on a release build: 16 pipelines and about 650 runs, in acts of 30 frames (the opening sweep, a lit chain, the time, the pulses that turn into the map, the replay on the map, the trace, the inside of a run and the grid). At least 280 samples pass through every act.
- **Visual QA (`4D2`)**: `scripts/capture-ui-visual.ps1 -Sublayer 4D2` takes `4d2-week`, `4d2-day`, `4d2-hover`, `4d2-filter`, `4d2-search`, `4d2-map`, `4d2-replay`, `4d2-live`, `4d2-trace`, `4d2-inside`, `4d2-review`, `4d2-report`, `4d2-grid`, `4d2-large` and `4d2-empty`. `4d2-project` with `-Workspace <folder>` opens a real folder with the real core. `scripts/open-visual-demo.ps1 -Scenario demo-4d2` opens the demonstration to use by hand.
- Evidence record: [Feature 28 Sublayer 4D2 validation](../quality/f28-4d2-validation-2026-12-23.md).

## Feature 28 Layer 4D5a `Home`

Run `cargo nextest run --locked --workspace -E 'test(home_v4) or test(home_reading) or test(needs_you)' --retries 0` for focused 4D5a regressions.

- **Reading (`home_reading_tests`)**: On a real database: every project at once with its branch (a linked worktree and a commit without a branch too), only the files a run left different, and days of tokens that end at the midnight of the developer, also on the night the clocks change.
- **The sentences and the numbers (`home_v4::tests`)**: What happened by kind, what is only counted and where it leads, rework against the week before, a typical pulsation without the time that waited for the developer, the next run that should stop, the strip, and what is kept from one opening to the next.
- **The screen (`home_v4_tests`)**: A queue that answers and moves on, one answer for a key held down, the five cards of the architecture, one project or all of them, the search, the trip to another screen and back, a trip that is given up, and each day of the charts centred under its bar (`N235`).
- **On a real core (`home_v4_core_tests`)**: Two projects: the app opens on the Home, an answer reaches the database, a run of the other project opens that project, and one whose folder is gone leaves the Home as it was. No provider, and the worker is stopped first.
- **`ADR-039` 4D5a benchmark (`home-scale`)**: Run `scripts/benchmark-ui-latency.ps1 -Scenario home-scale -EnforceThresholds -Samples 320 -WarmupSamples 40` on a release build: 12 projects and 16 waits, in acts of 40 frames (the pulses under the pointer, answers one after the other, the page moving, the charts, one project and all of them, a screen that folds back).
- **Visual QA (`4D5a`)**: `scripts/capture-ui-visual.ps1 -Sublayer 4D5a` takes `4d5a-queue`, `4d5a-question`, `4d5a-loop`, `4d5a-confirm`, `4d5a-rule`, `4d5a-pulse`, `4d5a-since`, `4d5a-week`, `4d5a-system`, `4d5a-filter`, `4d5a-search`, `4d5a-resolved`, `4d5a-calm`, `4d5a-large` and `4d5a-wide`. `4d5a-project` with `-Workspace <folder>` opens a real folder with the real core. `scripts/open-visual-demo.ps1 -Scenario demo-4d5a` opens the demonstration to use by hand.
- Evidence record: [Feature 28 Sublayer 4D5a validation](../quality/f28-4d5a-validation-2026-12-23.md).

## Feature 28 Layer 4D5b `Forge`

Run `cargo nextest run --locked --workspace -E 'test(forge_v4) or test(reading_tests) or test(feature_forge::)' --retries 0` for focused 4D5b regressions.

- **Reading and choices (`create_feature_reading_tests`)**: On a real database: a creation with its talk, its cards and its agents, what may be chosen for a break, the grades of the developer, going on with the alternative or an older plan without Compass, a fourth feature that enters a full Now and waits to start, a card dragged without moving the others, and a delivery closed with a reason whose missing proofs the core counts.
- **The cards and the steps (`forge_v4::desk::tests`, `forge_v4::rupture::tests`)**: Health, proofs by the plan, a week of deliveries, what stops a batch, circles, who works on a creation and what an interrupted one says, and the drawing of the reach.
- **The screen (`forge_v4_tests`)**: Every place at three sizes, a card dragged past the limit, a page that folds into its card, evidence and reasons, a batch, a few words that become a feature in its wave, another plan, a break from its price to its approval, the fast path, version 2, drafts and notes that survive, and `Esc` one layer at a time.
- **On a real core (`forge_v4_core_tests`)**: What is done on the board reaches the database, and no creation begins without an agent. No provider, and the worker is stopped first.
- **`ADR-039` 4D5b benchmark (`forge-scale`)**: Run `scripts/benchmark-ui-latency.ps1 -Scenario forge-scale -EnforceThresholds -Samples 360 -WarmupSamples 40` on a release build: 63 features and 433 tasks, in acts of 40 frames (the columns under the wheel, a card held and dropped, a page that grows and folds, the tasks, the map under the pointer, a journey and the page of a break).
- **Visual QA (`4D5b`)**: `scripts/capture-ui-visual.ps1 -Sublayer 4D5b` takes the scenarios of `forge_v4/shots.rs` (`4d5b-board` to `4d5b-large-map`). `4d5b-project` with `-Workspace` opens a folder with the real core. `demo-4d5b` is the one to open by hand.
- **The whole journey without a model**: `cli_fixture` answers as Amber, Compass, Prumo and Sextant. Copied as `claude.exe` first in `PATH`, with a data folder and a user folder of its own and the Integrator on `claude` with the model `claude-haiku-4-5-20251001`, the real app goes from the first words to a feature on the board. `[fixture:ask-once]` in the words makes Amber ask.
- Evidence record: [Feature 28 Sublayer 4D5b validation](../quality/f28-4d5b-validation-2026-12-24.md).

## Feature 28 Layer 4D3 `Logs`

Run `cargo nextest run --locked --workspace -E 'test(logs_v4) or test(logs_reading)' --retries 0` for focused 4D3 regressions.

- **Reading (`logs_reading_tests`)**: On a real database: a step linked to its session, still running too, a session with no tokens measured, what the app wrote placed on the run going then and only there, one run whole with its request and recording, only by its project, a wait for the developer, a provider call with its redacted answer, and a payload that does not parse.
- **The view (`logs_v4::data::tests`, `logs_v4::term::tests`)**: Long outputs folded around their failures, calls and results as one block, patterns, run naming, what opens by itself, turns, facets, the histogram, a run that failed without a step saying so, and a line end cut between two pieces.
- **The screen (`logs_v4_tests`)**: Every state at three sizes, patterns and their occurrences, facets and chips, the search, the runs of one agent, the live run that stops following, the wheel, the terminal, arrivals from other screens, the whole output without a panel, keys after a click, and a run that ends while away, on a stand-in backend.
- **`ADR-039` 4D3 benchmark (`logs-scale`)**: Run `scripts/benchmark-ui-latency.ps1 -Scenario logs-scale -EnforceThresholds -Samples 400` on a release build: 793 runs, 5,660 events and an output past 5,000 lines, in acts of 40 frames (every event under the wheel, the histogram, a pattern, a row that grows into its run, the blocks and the tape, the replay, the terminal and the whole output, and the runs of one agent).
- **Visual QA (`4D3`)**: `scripts/capture-ui-visual.ps1 -Sublayer 4D3` takes `4d3-explorer`, `4d3-pattern`, `4d3-events`, `4d3-filtered`, `4d3-search`, `4d3-run`, `4d3-live`, `4d3-terminal`, `4d3-full`, `4d3-raw`, `4d3-agent`, `4d3-waiting`, `4d3-large`, `4d3-empty` and `4d3-loading`. `scripts/open-visual-demo.ps1 -Scenario demo-4d3` opens the demonstration to use by hand.
- Evidence record: [Feature 28 Sublayer 4D3 validation](../quality/f28-4d3-validation-2026-12-24.md).

## Feature 28 Layer 4D1 `Observatory`

Run `cargo nextest run --locked --workspace -E 'test(observatory_v4) or test(sky_survey) or test(sky_reading) or test(what_an_agent_read)' --retries 0` for focused 4D1 regressions.

- **Reading (`sky_survey_tests`, `logs_reading_tests`)**: On a real project with Git and the Sky index: notes, Stars, Lines and folders; another branch without touching the checkout; a branch over a tag of the same name; a new branch that claims nothing before its index; names of Git that would lead out of a folder; the words, literals, authors and commits of a note; and what an agent read, from the answers of its session.
- **The shape and the light (`land`, `chart`, `flight`)**: Regions that stay when a folder comes, names inside the oval, notes by region, light and rank, the same figure for the same Stars, and the flight of van Wijk and Nuij.
- **The screen (`observatory_v4::tests`, `observatory_v4_tests`)**: Every place at three sizes, a note that gives the very same camera back with `Esc`, reduced motion, keys after a click, the search, what a run read, another branch that changes nothing, another project, the arrival from a block and the way back, and the load: count, sample, limits, quota, pause, stop, branch warning, the three ways to begin and an answer without the panel.
- **Columns that hold still (`steady_tests`)**: What is under the pointer stays while lines come in above, several at once or going away; after the pointer left; with the wheel; and another page begins at its top.
- **`debug_bounds` in a test window**: GPUI never forgets a selector it drew once. Look for what must not be there in a window that opens on that state, or ask the model.
- **`ADR-039` 4D1 benchmark (`observatory-scale`)**: Run `scripts/benchmark-ui-latency.ps1 -Scenario observatory-scale -EnforceThresholds -Samples 480` on a release build: 10,000 notes in acts of 60 frames (closer and back, the pointer over a region, notes that open and close, what a run read, the search and one type of note, another branch and another project).
- **Visual QA (`4D1`)**: `scripts/capture-ui-visual.ps1 -Sublayer 4D1` takes the scenarios of `observatory_v4/shots.rs` (`4d1-whole` to `4d1-files`). `4d1-project` with `-Workspace` opens a folder with the real core. `demo-4d1` is the one to open by hand: its agent goes from note to note, and its load answers the buttons without a model.
- Evidence record: [Feature 28 Sublayer 4D1 validation](../quality/f28-4d1-validation-2026-12-24.md).

## Feature 28 Layer 4D4 `Workspace`

Run `cargo nextest run --locked --workspace -E 'test(workspace_v4) or test(workspace_reading) or package(ikore-editor) or package(ikore-media)' --retries 0` for focused 4D4 regressions.

- **Readers (`ikore-editor`)**: Pages with callouts, tasks, tables, badges and Mermaid; code colors and symbols; JSON, YAML and TOML trees; CSV; diffs and merges; ZIP listings; Word, PowerPoint and Excel files; the letters of a font; and documents made to be endless.
- **Audio, video and PDF (`ikore-media`)**: The files of `crates/ikore-ui/assets/demo` are opened, played and drawn by Windows without sound, and an open file can still be written and deleted. A machine without the media pieces of Windows gets an error, which the tests accept. `cargo run -p ikore-media --example make_demo` makes the two files again.
- **Reading and saving (`workspace_reading`, `ikore-test-support/tests/integration_large/workspace_reading.rs`)**: Over a real Git repository: ignored files, another branch without touching the checkout, history, and a save refused when the file changed on disk or an execution holds it.
- **The screen (`workspace_v4_tests`)**: Every state opens; tabs, links, Coordinates and the way back; the search of files, symbols, words and lines; a note in another language refused; the caret while writing; an unreadable project; and rows that stay under the pointer when a file appears above them. Also tabs of one width that close under a pointer that does not move, a tree that never climbs by itself, the writer's name that slides once, tasks ticked in the page, a drawing seen closely, words picked, copied and found, and the keys left to a field that has the keyboard.
- **`ADR-039` 4D4 benchmark (`workspace-scale`)**: Run `scripts/benchmark-ui-latency.ps1 -Scenario workspace-scale -EnforceThresholds -Samples 720` on a release build: 12,000 files and a source of 20,000 lines in acts of 45 frames (the tree under the wheel, the long source with authorship, the search, tabs and back, a page, an agent writing, another branch with the panel, the changes, a video that plays for two acts, and a PDF with a workbook). A full turn is 495 frames.
- **Visual QA (`4D4`)**: `scripts/capture-ui-visual.ps1 -Sublayer 4D4` takes the scenarios of `workspace_v4/shots.rs` (`demo-4d4`, then `4d4-*`). `4d4-project` with `-Workspace` opens a folder with the real core. `scripts/open-visual-demo.ps1 -Scenario demo-4d4` opens the demonstration to use by hand.
- Evidence record: [Feature 28 Sublayer 4D4 validation](../quality/f28-4d4-validation-2026-12-25.md).

## Feature 28 Layer 4 finishing pass 1 (`Companion`, `Settings`, `Logs`)

Run `cargo nextest run --locked --workspace -E 'test(logs_v4) or test(companion) or test(settings) or test(selectable_message) or test(the_keys_still_answer)' --retries 0` for focused regressions of the first finishing pass.

- **What the eye measures (`logs_v4_tests`, `companion_hub_tests`, `layout_tests`)**: Blocks clear of the edges and of the minimap, rows of the conversations inside their margin, the bar of a run on two lines at both sizes with its gaps, a ring around the chosen block, a command that still runs up to the present on the tape, and the open page in view in the list of Settings.
- **The keyboard after a click (`logs_v4_tests`, `pulsations_v4_tests`)**: The keys of the screen answer after a click on a button, Space acts once, a control reached with Tab keeps Space, and the shell takes the keyboard back when what had it leaves the screen (`screen_focus.rs`).
- **Words with a shape (`selectable_message`, `ikore-editor`)**: Code and strong words of a reply have letters of their own, and what is selected and copied stays the plain text.
- **Visual QA**: `demo-4e` opens the three screens to use by hand, the Logs with their week. `4e-settings-<page>` takes any page of Settings on the demonstration, with the ids of `SettingsPage::id`; `4e-settings-search` takes the search. `4e-project-settings-<page>` with `-Workspace <folder>` opens the page on a real folder with the real core.
- Evidence record: [Feature 28 Layer 4 finishing pass 1 validation](../quality/f28-acabamento-1-validation-2026-12-24.md).

## Feature 28 Layer 4D6: Notes

Run `cargo nextest run --locked --workspace -E 'test(notes_v4) or test(companion_notes) or binary(f28_notes_v4_upgrade)' --retries 0` for focused regressions.

- **The screen (`notes_v4_tests`)**: The wall and its groups, filters and search, the page with Undo, "Review new", "Start a feature", the Home line, voice states and the two window sizes, on the demonstration. `debug_bounds` keeps the name of an element that left the screen, so assert on the state of the model that something is gone.
- **On a real core (`notes_v4_core_tests`)**: A typed capture stored and redacted before the Scribe, the wall of two projects, two marks in a row and "Start a feature" of another project. The roles are set to a custom command line, which the host refuses before starting any process: no model is called.
- **Core and upgrade (`companion_notes::v4_tests`, `f28_notes_v4_upgrade`)**: Marks, Undo and the list of every project; `V115 -> V116` on real notes, a second open and an interrupted migration.
- **`ADR-039` `notes-scale`**: Run `scripts/benchmark-ui-latency.ps1 -BinaryPath target/release/ikore.exe -Scenario notes-scale -WindowSize 1440x900 -EnforceThresholds -OutputPath <abs-path>/ui-latency-4d6-notes.json` (12 projects, about 170 notes: the wall, the filters, a note that grows into its page, "Review new", the search, a capture, the voice and the panel).
- **Visual QA**: `scripts/capture-ui-visual.ps1` takes `demo-4d6` and the `4d6-*` scenarios of `notes_v4/shots.rs`; `-Scenarios 4d6-project -Workspace <folder>` opens a real folder with the real core.
- Evidence record: [Feature 28 Sublayer 4D6 validation](../quality/f28-4d6-validation-2026-12-25.md).

## Feature 28 Layer 4 finishing pass 2 (`Workspace`, `Notes`)

Run `cargo nextest run --locked --workspace -E 'package(ikore-editor) or test(workspace_v4) or test(notes_v4) or test(coded_text) or test(companion_notes)' --retries 0` for focused regressions of the second finishing pass.

- **Logs in columns (`ikore-editor` `tables`, `workspace_v4::files`, `workspace_v4_tests`)**: The parts of a line, the sign that begins a word, a line that does not fit its columns, the whole file measured when it is read, and a stretch picked over the columns that is still the line as it is written.
- **The place in view (`workspace_v4_tests`)**: The title of a page and the symbol of the code follow the reading, by line, since names repeat.
- **A page written again under a pick (`workspace_v4_tests`)**: What was picked cannot end inside a letter of the new text, which ends a release build.
- **Code in a sentence (`coded_text`)**: The runs of a text whose code has the letters of a terminal; a back quote that closes nothing is a letter.
- **Notes that cannot be read (`notes_v4_tests`, `notes_v4_core_tests`, `notes_fixture::readable`)**: The wall says so and `Try again` reads them, on a real core.
- **Visual QA**: `4d6-unread` is the wall of a reading that failed. `demo-4d4` and `demo-4d6` open the two screens to use by hand.
- **A real folder is not cut from providers**: With `4d4-project` and `4d6-project` the core is the real one, and it reads keys from the credential store of the system even with an isolated `IKORE_DATA_DIR`. Only read there: a note captured on it asks a model.
- Evidence record: [Feature 28 Layer 4 finishing pass 2 validation](../quality/f28-acabamento-2-validation-2026-12-26.md).

## Feature 28 Layer 4F: live icons and quota rings

Run `cargo nextest run --locked --workspace -E 'test(live_icon) or test(rail_tests) or test(quota) or binary(/f28_quota/)' --retries 0` for focused regressions.

- **The icons (`live_icon::tests`, `animated_icon::tests`)**: The still drawings the app had, both ends of every scene on its drawing, at least 60 positions and 3 moving pieces for the icons of the rail, no piece cut by its picture, and no folder of frames without a clip.
- **The rail (`rail_tests`)**: The four corners of every button in both heights, with the neighbour still; the focus of the keyboard; a press on an icon that finished; reduced motion and a rail at rest without a frame asked. `animated_icon::take_plays` lists the icons that started.
- **What a ring says (`quota_ring::tests`)**: The windows an account reports, the limit of 30%, what lights the dot, a window that turned, an extra account, and each provider told apart with a contrast of 3:1 on both themes.
- **The card (`quota_ring::tests`)**: A pointer that passes opens nothing and moves nothing; a click opens the card and another closes it; the keyboard in and back; and every situation inside the narrowest window. The rings move once, with their first numbers, and the bars of a card each time it opens. A button that has the focus is pressed when the key goes **up**, so a test sends both events.
- **The sources (`quota::meter_tests`, `terminals::plan_usage`, `f28_quota_usage_request_e2e`)**: `get_usage` against the fixture CLI, never the real one; the limits of a model that hold nothing back; and the queue that waits before the first run of the day. `a_cli_that_renews_its_sign_in_is_never_ended_in_the_middle` has the fixture still writing its new sign-in when the answer came, and when the app closed: ended there, a real CLI leaves the developer signed out.
- **Upgrade (`f28_quota_request_upgrade`)**: `V116 -> V117` beside a history that keeps its shape.
- **`ADR-039` `rail-live`**: Run `scripts/benchmark-ui-latency.ps1 -BinaryPath target/release/ikore.exe -Scenario rail-live -Samples 600 -WindowSize 1440x900 -EnforceThresholds -OutputPath <abs-path>/ui-latency-4f-rail.json`. The script walks the pointer of that window alone, by messages, over the rail and the rings. Every report counts the frames the icons and the rings asked for after the warm-up (`iconFramesAsked`, `ringFramesAsked`). In the `idle` scenario both must be zero: use `-WarmupSamples 240`, because a state of the status bar plays once while the app opens. An app opened to be measured reads no account, so no CLI of the machine starts.
- **Visual QA**: `4f-icons` and `4f-icons-around` paint every icon at eleven instants, because a still capture shows no movement. `4f-rings` has every situation of a ring, and `4f-card-<codex|claude|antigravity|low|over|turned|stale|extra|notice|signed-out>` keeps a card open. `demo-4f` is for the hand: its Refresh spends 9% of Claude's 5 hours.
- Evidence record: [Feature 28 Sublayer 4F validation](../quality/f28-4f-validation-2026-12-26.md).

## Feature 28 Layer 4G: typefaces and profiles

- **The files (`appearance::font_catalog`)**: the SHA-256 of every embedded file against [its record of origin](../crates/ikore-ui/assets/fonts/README.md), the name each gives itself, its permission to be embedded and its license.
- **What Windows serves (`appearance::font_tests`, Windows only)**: the tests of a screen use a text system that knows no typeface, so these open a real one, in a window nobody sees. For every family: the ink of 400, 500, 600, 700 and the italic against the file itself, so a weight cannot stand in for another; an embedded file before an installed one of the same name; a bad file that costs only its own family; one cell per letter in code, with no sign joined to the next; and a caret that stops at each letter, with an emoji and wide letters in the line. Two lean on typefaces every Windows has: Verdana, for the one of the same name, and the emoji and wide letters of the caret. On a machine without the families installed, they fail with `font not found` when the embedded ones are left out.
- **The catalogue (`appearance::profile_tests`)**: every colour of the six profiles, in both modes, against `approved_colors.json`, the record of what was approved; the radii, contours and shadows; and the v4 against the values it had before there was a catalogue. A screen asks `theme` for a role, never a profile by name.
- **Saving the choice (`appearance::service_tests`, `appearance::preferences`)**: `appearance::service` writes `ui.appearance` first and changes the look after, once for every window. The tests open a real database three times, and put a store in front that fails before the write, fails after it, is slow or cannot be read. A record this app cannot use (cut, newer, of a profile that left) stays as it is until the person replaces it. `ui.theme` is only read from there.
- **From 12H on**, normal launches offer the six profiles in `Settings › General › Appearance` and open in `Ikore Default`, preserving a legacy `ui.theme` mode (`Dark` or `Light`, defaulting to `Dark`) without writing until the first `Apply` (falling back safely to `v4` if the default typefaces are unavailable; `service::start(..., false, ...)` preserves the legacy `v4` / `ui.theme` compatibility test coverage). `IKORE_VISUAL_QA_FAIL_SAVES` and `IKORE_VISUAL_QA_PROFILE` (including `-Look v4` for historical comparison) stay strictly gated behind QA/demo sessions (`VisualQaSession::under_qa()`).
- **Settings › General › Appearance (`settings_appearance_tests`)**: a hundred tries with no write, no change of the app and no caption painted; every way out of the draft; one write for a double press; a failure said in the foot and tried again; a change made in another window; a saved choice that is replaced in two presses; the keyboard alone; and the foot in sight with nothing sticking out from 960 x 640 up. `Ctrl+K` lies over Settings, and its theme entry changes the draft.
- **The outline (`appearance::geometry`)**: 2 px take the room of 1. The words, the size and the click stay where they were.
- **Visual QA**: `4g-fonts` puts the six pairs side by side. `-Look <profile>` (or `-Look v4` for historical comparison) in `scripts/capture-ui-visual.ps1`, `scripts/open-visual-demo.ps1`, and `scripts/benchmark-ui-latency.ps1` draws any scenario with a specific look: its typefaces, colours and shadows; omitting `-Look` uses `ikore-default` from 12H on. The shell, reading views, technical views, and exceptions use profile corners, dividers, outlines, and approved contrast tokens. The capture stops if the app drew another look. An unknown scenario name stops the app instead of opening the real one.
- **The profiles by hand**: `scripts/open-visual-demo.ps1 -Scenario demo-4g` offers them over demonstration data, with a real database in a folder of its own. `-Again` opens that folder a second time, and `-FailSave` makes the first save fail.
- **The profiles in captures**: `4g-try-<profile>-<dark|light>-<runs|logs|diff>`, with `-details` at the end for the open details, are the 72 states of the preview. `4g-saving`, `4g-failed`, `4g-conflict`, `4g-fallback`, `4g-replace`, `4g-unread`, `4g-palette` and `4g-search` are the others. `-Look` says which profile is in use around them.
- **`ADR-039` `appearance-preview` and `appearance-apply`**: `scripts/benchmark-ui-latency.ps1 -Scenario appearance-apply -Samples 1200 -TimeoutSeconds 60 -EnforceThresholds`. The first tries a profile every eight frames; the second saves and shows one over the Companion at scale, from the widest letters to the narrowest and back, and between two of them only the mode. Besides the frames, the report has `choices`: from a choice to the frame after the one that drew it, with the first apart, against 100 ms and 250 ms.
- **Changing a file**: `scripts/prepare_typefaces.py` makes the two that are not as published (Iosevka and Space Grotesk). Update the SHA-256 in the record.
- **Shell and reading-surface geometry and contrast** (`appearance::surface_tests`, `settings_appearance_tests`, `companion_list::appearance_tests`, `pipelines_v4_focus_tests`) cover control and sheet radii, asymmetric insets (`control_insets`), hit areas and non-intercepting invisible jump buttons, full-opacity stroke-width edge progress on Pipelines, `REM = 15.0` Settings focus rings, distinct 2 px selected-control focus rings, WCAG AA status-bar and stepper badges (`theme::attention_badge`, `widgets::stepper_current_colors`), full-opacity dashed archived/declined cards, wrapped Companion list headers within `296 px`, the footer across 432 preview states, and a live workspace during six profile changes (118 conversations, three incoming replies, three active runs, a Unicode draft, a selected pipeline node, a scroll anchor, and a log query). Run `cargo nextest run --locked -p ikore-ui --profile strict -E 'test(appearance)'` for the focused appearance suite.
- **Window scale** on Windows can be simulated in the disposable QA client with `-ScalePercent 100`, `125`, `150` or `200`. Without the option the physical monitor is used. Check the effective viewport, scale, profile version, core connection, canonical scenario name and number of print attempts in the manifest. The driver rejects stale frames that show the unshaded rail behind a profiled modal.
- **12G paired release timing**: Measure `idle`, `shell-single-page`, `home-scale`, `forge-scale`, `pipelines-v4-scale`, `review-large-diff`, `notes-scale`, `companion-scale`, `dock-closed`, `dock-three-streams`, `agents-canvas-physics`, `appearance-preview`, and `appearance-apply` in `-Look high-contrast` at `1280x800` on an idle machine against the preserved baseline executable (`Samples=400`, `1200` for `appearance-*`, `WarmupSamples=30`).
- [12G validation record](../quality/f28-4g-reading-validation-2026-12-27.md)
- Evidence record: [Feature 28 Sublayer 4G typefaces](../quality/f28-4g-fonts-validation-2026-12-26.md).

### 4G technical views (12H)

Run `cargo nt --profile strict -E 'package(ikore-ui) & (test(/appearance/) | test(=agents_view::tests::agents_strings_are_english))'` with four test threads. Exercise the Workspace tab widths against the text system, both profile orders for the author gutter, reverse mouse selection, CRLF and tab clipboard contents, UTF-16 composition, the dirty editor across all twelve looks, 6-digit line numbers, code, log, data-tree, search-hit, notice-strip, file-tree, pill (`pill_ink`/`pill_ground`), selected-link, and agent-console stdout contrast, recorded terminal output, dashed variable slots, zero-shift keyboard focus on Logs segments (`ringed_padded`), and 2 px control outlines/dividers across Logs and Review. Compare real views with the matching Settings examples in both motion modes and verify 11-scenario paired release latency (`idle`, `shell-single-page`, `forge-scale`, `pulsations-scale`, `dock-three-streams`, `workspace-scale`, `logs-scale`, `review-large-diff`, `agent-dock-streams`, `appearance-preview`, `appearance-apply`) on an idle machine. See the [12H evidence](../quality/f28-4g-technical-validation-2026-12-28.md).

### 4G finish and acceptance (12I)

Run `cargo nt --profile strict -E 'package(ikore-ui) & test(/finish3/)'` for what the joint review of every screen left behind, always over the twelve looks:

- **Meters and steps** (`Surface::track`, `Surface::unfilled`): where the divider is as strong as a mark, the empty part of a bar is a line and the step to come is a ring. Never fill the rest of a meter with `theme::border()` by hand.
- **The chosen row on the canvas** (`theme::chosen_on_canvas`): it shows at least three quarters of what the row under the pointer does.
- **The keyboard** (`Surface::focus_row`): a row, a line or an icon with no border of its own takes a 2 px ring and nothing moves. Call it after the insets, the size and the border of the element, which it reads. A text link takes an underline.
- **The page list of Settings** (`every_page_opens_without_a_pointer`): one stop for Tab, the arrows walk it, and only a press opens. Among the results of a search Tab stops at each.
- **Small squares** (`Surface::mark_corners`): a checkbox or the square of a run keeps its shape in the round looks.
- **The rounds on a cell of Pulsations** (`grid::number_on`): 4.5 to 1 over the fill, 7 to 1 in High Contrast.
- **The words**: no `(s)` in a sentence of the app (`widgets::plural`), and one backdrop for every window (`theme::scrim`).
- **A demonstration keeps its data** (`home_v4_core_tests`): detaching the core drops the readings on their way. Before that, an empty reading that came late emptied the Home of a capture.

[12I acceptance record](../quality/f28-4g-acceptance-2026-12-29.md).
