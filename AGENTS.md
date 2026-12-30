# AGENTS.md

Instructions for coding agents (Claude Code, Codex, Antigravity, and others)
working in this repository. Keep this file short; the details live in the linked
documents.

## What this is

Ikore is a native Windows desktop app in Rust (GPUI, no web stack). Rust 1.98.0
is pinned by `rust-toolchain.toml`. The workspace is in `crates/`:

| Crate | Role | Local dependencies |
|---|---|---|
| `ikore-contracts` | Shared serializable contracts | none (serde only) |
| `ikore-text-policy` | Shared English policy and secret redaction | contracts |
| `ikore-sky` | Sky Observatory format, search, and human edits | text-policy |
| `ikore-terminal` | Native terminal, CLI runtime, process-tree control | contracts |
| `ikore-voice`, `ikore-media`, `ikore-editor`, `ikore-mcp` | Leaf subsystems | none |
| `ikore-core` | Host: SQLite persistence, orchestration, LLM | contracts, text-policy, terminal, voice, sky |
| `ikore-test-support` | Test harnesses, fixtures, large integration tests | core, sky |
| `ikore-ui` | GPUI interface | core, editor (dev: test-support) |
| `ikore-app` | Desktop binary | core, ui |

`scripts/check-crate-boundaries.ps1` enforces these edges. Architecture:
[docs/architecture.md](docs/architecture.md); decisions: [docs/adr](docs/adr/README.md).

## Verify a change: test tiers

The test runner is [cargo-nextest](https://nexte.st), configured in
[.config/nextest.toml](.config/nextest.toml). Install it once (official
prebuilt binary, about 8 MB):

```powershell
curl.exe -LsSf https://get.nexte.st/latest/windows -o "$env:TEMP\nextest.zip"
Expand-Archive "$env:TEMP\nextest.zip" -DestinationPath "$env:USERPROFILE\.cargo\bin" -Force
cargo nextest --version
```

Use [scripts/test-tier.ps1](scripts/test-tier.ps1). It selects the crates you
changed (git diff against the merge-base with `origin/main`) plus every crate
that depends on them, then runs fmt, crate boundaries, Clippy and the tests:

| Tier | When | Command | Typical time (8 threads, warm build) |
|---|---|---|---|
| `fast` | After each edit; the default agent check | `scripts/test-tier.ps1` | ~40 s for a UI change; ~3 min when `ikore-core` or a shared crate changed |
| `affected` | Before committing | `scripts/test-tier.ps1 -Tier affected` | up to the full run, depending on the crates |
| `full` | Before a PR, after migrations, dependency or toolchain changes | `scripts/test-tier.ps1 -Tier full` | ~14 min |
| Stage 7 gate | Release qualification | `scripts/gate-stage7.ps1` | ~14 min of tests + release build (LTO) |

- `fast` skips the large end-to-end tests and the tests measured at 5 s or more.
  `affected` and `full` run them. Never report a change as verified on `fast` alone
  when it touches migrations, the CLI runtime, process control or pipelines.
- `-Crates ikore-ui` replaces the git diff with an explicit crate list.
  `-ListOnly` prints the selection and the commands. `-TestsOnly` skips fmt and Clippy.
- From bash, run `.ps1` scripts as `powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/<name>.ps1 ... > log 2>&1`.
  Do not use `*>` inside PowerShell 5.1: it turns cargo's stderr into errors.

Ad-hoc runs: `cargo nt` is `cargo nextest run --locked --workspace`.

```powershell
cargo nt -E 'package(ikore-ui)'                  # one crate
cargo nt -E 'test(/persistence_service::serial/)' # a module (regex)
cargo nt -E 'test(=exact::test::name)'            # one test
cargo nt --profile strict -E '...'                # no retries, stop at first failure
```

**Always keep `--workspace` and filter with `-E`.** `-p <crate>` changes the
unified feature set and recompiles `ikore-core` (several minutes). Doctests are
not run by nextest; `cargo test --locked --workspace --doc` runs them (the
`affected` and `full` tiers do). The older `cargo test-*` aliases still work, but
they are about five times slower.

## Reading a result

- `FLAKY` means a test failed and then passed on a retry (`retries = 2`). Never
  treat it as green evidence for code you changed; rerun it with
  `--profile strict`. The known causes are in
  [docs/testing.md](docs/testing.md#flaky-tests).
- `SLOW` after 60 s is only a notice. A test is killed after 5 minutes.
- Per-test times are in `target/nextest/<profile>/junit.xml`. Each tier run
  writes a summary to `target/test-tier/`.

## Writing tests

- A new test database is copied from a migrated template
  ([docs/testing.md](docs/testing.md#database-template)): opening one costs about
  30 ms instead of 4.5 s. A new migration builds a new template automatically.
  Do not add tests that migrate from an empty file unless the migration path
  itself is under test.
- Inject time (`Clock`, `ManualClock`). Do not compare the wall clock against a
  budget, and do not sleep to wait for an event; poll for the state instead.
  Each nextest test runs in a fresh process, so lazy statics (such as regexes)
  are cold in every test.
- Put end-to-end tests in `ikore-test-support/tests/integration_large`
  (4 workers), CLI executor probes in `cli_executor` (2), and short tests
  without heavy subprocesses in `integration_fast` (default pool). Register
  each module in its group's `main.rs`. All three skip the fast profile.
- Filters must select real tests: check with `cargo nextest list --workspace -E '...'`.
- After a complete run on an idle machine, run `scripts/update-slow-tests.ps1`
  and commit `.config/nextest.toml` if the slow list changed.

## Repository rules

- `main` accepts changes only through pull requests. Commit messages are in
  English and follow Conventional Commits ([CONTRIBUTING.md](CONTRIBUTING.md)).
- Do not add network, keyring or real-provider access to default tests. Opt-in
  live tests are `#[ignore]` and documented in [docs/testing.md](docs/testing.md).
- `third_party/gpui` is vendored; every change needs an entry in
  `third_party/gpui/IKORE-PATCHES.md`.
- Dated evidence (benchmarks, validation reports) goes in [quality/](quality/README.md).
