# Feature 28 · Layer 4 closing: Stage 7 gate and release latency (2026-12-29)

This report records the technical Stage 7 gate and the full `ADR-039` / `4F` / `4G` release
latency verification on the consolidated Feature 28 Layer 4 integration branch prior to the final
full-tier test pass, integrated user journeys, visual capture, and merge to `main`.

## Scope and environment

| Field | Value |
|---|---|
| Date | `2026-12-29` (`UTC-03:00`) |
| Integration branch | `feat/f28-camada-4` |
| Commit validated | `26b59a63208105393e41c3a487f65b91dcb6d2df` (merge commit of PR #133) |
| Release binary | `<repo>/target/release/ikore.exe` |
| Binary size | `86,618,624` bytes (`86.62 MB` decimal / `82.61 MiB`) |
| Binary SHA-256 | `7FA91F778F0EB9A956786E661110530166EA4FCA15B914D1248385AF81D8B910` |
| Operating system | Windows 11 Home `10.0.26300` (Build `26300`, `x86_64-pc-windows-msvc`) |
| Hardware | Intel Core Ultra 7 258V (`8C/8T`), Intel Arc 140V GPU (`16 GB`) |
| Display | `2,880 x 1,800` at `120 Hz` |
| Benchmark window & look | `1440 x 900`, `ikore-default` |
| Execution policy | 100% offline for app, smoke, tests, and benchmarks (`IKORE_DISABLE_QUOTA_ENDPOINTS=1`, `HVC_DISABLE_QUOTA_ENDPOINTS=1`, isolated `IKORE_DATA_DIR`); network used only by `cargo-audit` in Stage 7 to refresh the RustSec advisory database |

The release latency battery, at-rest `4F` check, and isolated `4G` SQLite write probe reused the
exact Stage 7 release binary above without recompiling or modifying any code.

## Stage 7 gate summary (`scripts/gate-stage7.ps1` on `26b59a6`)

Executed in a single pass (`2026-12-29T14:41:32Z` to `2026-12-29T15:29:18Z`, `NEXTEST_TEST_THREADS=4`,
archived under `<repo>/target/visual-qa/13-final-26b59a6/stage7/`). Verdict: **10/10 passed**
(`passed: true`, `exitCode: 0`) in **`2,865.792 s`** (`47 min 45.792 s`).

| # | Gate step | Duration (s) | Passed | Exit code |
|---:|---|---:|:---:|---:|
| 1 | GPUI/Rust-only structure (`check-gpui-structure.ps1`) | 0.633 | Yes | 0 |
| 2 | Crate dependency boundaries (`check-crate-boundaries.ps1`) | 0.210 | Yes | 0 |
| 3 | `cargo fmt` | 12.864 | Yes | 0 |
| 4 | Clippy (`-D warnings`) | 3.625 | Yes | 0 |
| 5 | Rust tests (`nextest`) | 1,664.009 | Yes | 0 |
| 6 | Rust doctests | 17.590 | Yes | 0 |
| 7 | GPUI release build (LTO) | 1,134.235 | Yes | 0 |
| 8 | Windows GPUI smoke (`smoke-windows.ps1`) | 2.623 | Yes | 0 |
| 9 | Rust licenses and sources (`audit-supply-chain.ps1`) | 4.979 | Yes | 0 |
| 10 | Rust advisories (`audit-advisories.ps1`) | 6.528 | Yes | 0 |
| — | **Total** | **2,865.792** | **Yes** | **0** |

Key Stage 7 receipts:

- **Test suite (`nextest` + doctests):** **4,789 passed**, **34 skipped**, **0 failed**, **0 flaky**
  across 111 test binaries (no strict-mode rerun required), plus **7/7 doctests passed**.
- **Windows smoke (`smoke-windows.ps1`):** `gracefulShutdown = true`, `exitCode = 0`, isolated
  SQLite database created and removed cleanly.
- **Supply chain (`supply-chain.json`):** `553` resolved packages on `x86_64-pc-windows-msvc`,
  project license `GPL-3.0-or-later`, `0` workspace license mismatches, `0` denied licenses,
  `0` missing license metadata, `0` out-of-policy sources, **`technicalPassed = true`**,
  **`distributionAllowed = false`**, **`legalBlockers = 1`** (`zed-55470`, binary distribution
  remains blocked by maintainer policy until an explicit release decision is recorded).
- **RustSec advisories (`cargo-audit v0.23.0`):** `passed = true`, `cargoAuditExitCode = 0`,
  **`0` vulnerabilities** (informational warnings: `11` unmaintained, `5` unsound, `5` yanked)
  against advisory database commit `a55cc7fefab101e5223852f9110e3f61692a139b` (`2026-12-29`,
  covering `RUSTSEC-2026-0724`).

## Release latency (`ADR-039`, all 19 scenarios)

All 19 scenarios ran sequentially via [`scripts/benchmark-ui-latency.ps1`](../scripts/benchmark-ui-latency.ps1)
with `-BinaryPath target\release\ikore.exe -Look ikore-default -WindowSize 1440x900 -TimeoutSeconds 90 -EnforceThresholds`
and `IKORE_DISABLE_QUOTA_ENDPOINTS=1` / `HVC_DISABLE_QUOTA_ENDPOINTS=1`. The session `idle`
baseline ran once first (`-Samples 400 -WarmupSamples 30`, `370` measured frames) and was passed via
`-IdleReport` to the other 18 scenarios (`-Samples 400 -WarmupSamples 30` for the 16 standard/scale
scenarios; `-Samples 1200 -WarmupSamples 30` for `appearance-preview` and `appearance-apply`,
yielding `1,170` measured frames and `149` warm appearance choices each). Artifacts are archived
under `<repo>/target/visual-qa/13-final-26b59a6/latency/`.

Thresholds (`ADR-039` / [`scripts/lib/latency-verdict.ps1`](../scripts/lib/latency-verdict.ps1)):
**`P99 <= 16.67 ms`** and **`P95 <= idleP95 + 4.00 ms`** (`<= 13.259 ms` for this session's
`idle` P95 of `9.259 ms`).

- **Result:** **19/19 passed on the first attempt (`0` retries)**.
- **Highest P99 across all 19 scenarios:** `appearance-apply` at **`14.924 ms`** (headroom `1.746 ms` below `16.67 ms`).
- **Highest P95 delta over session `idle`:** `appearance-apply` at **`+3.636 ms`** (`12.894 ms` vs `9.259 ms`, headroom `0.364 ms` below `+4.000 ms`).

| Scenario | Measured samples | P50 (ms) | P95 (ms) | Delta vs idle P95 (ms) | P99 (ms) | Private mem P95 (MiB) | `fixtureReady` | Passed |
|---|---:|---:|---:|---:|---:|---:|:---:|:---:|
| `idle` | 370 | 8.349 | 9.259 | — | 10.345 | 174.16 | `true` | `true` |
| `dock-closed` | 370 | 8.322 | 9.365 | +0.106 | 10.608 | 175.12 | `true` | `true` |
| `dock-three-streams` | 370 | 8.329 | 9.036 | -0.222 | 10.588 | 201.35 | `true` | `true` |
| `agent-dock-streams` | 370 | 8.337 | 9.309 | +0.051 | 10.055 | 178.77 | `true` | `true` |
| `agents-canvas-physics` | 370 | 8.334 | 9.704 | +0.445 | 10.618 | 179.52 | `true` | `true` |
| `shell-single-page` | 370 | 8.339 | 9.225 | -0.033 | 9.784 | 228.34 | `true` | `true` |
| `pipelines-v4-scale` | 370 | 8.333 | 9.626 | +0.367 | 10.480 | 176.95 | `true` | `true` |
| `review-large-diff` | 370 | 8.306 | 9.735 | +0.476 | 11.298 | 232.28 | `true` | `true` |
| `companion-scale` | 370 | 8.295 | 10.283 | +1.024 | 11.707 | 204.81 | `true` | `true` |
| `pulsations-scale` | 370 | 8.346 | 9.339 | +0.080 | 10.860 | 243.61 | `true` | `true` |
| `home-scale` | 370 | 8.341 | 9.401 | +0.142 | 10.020 | 278.11 | `true` | `true` |
| `forge-scale` | 370 | 9.281 | 12.120 | +2.862 | 14.013 | 323.48 | `true` | `true` |
| `logs-scale` | 370 | 8.347 | 9.678 | +0.420 | 11.942 | 354.92 | `true` | `true` |
| `observatory-scale` | 370 | 8.340 | 9.653 | +0.395 | 10.190 | 503.53 | `true` | `true` |
| `workspace-scale` | 370 | 8.311 | 10.043 | +0.785 | 11.791 | 362.59 | `true` | `true` |
| `notes-scale` | 370 | 8.328 | 9.504 | +0.246 | 10.287 | 306.22 | `true` | `true` |
| `rail-live` | 370 | 8.335 | 9.664 | +0.405 | 10.843 | 266.44 | `true` | `true` |
| `appearance-preview` | 1,170 | 8.257 | 10.661 | +1.403 | 12.115 | 267.01 | `true` | `true` |
| `appearance-apply` | 1,170 | 9.087 | 12.894 | +3.636 | 14.924 | 282.11 | `true` | `true` |

## Sublayer 4F at-rest verification

Per [docs/testing.md](../docs/testing.md) and [f28-4f-validation-2026-12-26.md](f28-4f-validation-2026-12-26.md),
a dedicated release `idle` pass (`idle-4f-rest.json`) ran with `-Samples 1440 -WarmupSamples 240`,
discarding the initial half-second status-bar startup animation and measuring exactly `1,200` steady
frames at rest.

| Run | Warmup frames | Measured frames | `iconFramesAsked` | `ringFramesAsked` | P50 (ms) | P95 (ms) | P99 (ms) | Passed |
|---|---:|---:|---:|---:|---:|---:|---:|:---:|
| `idle-4f-rest` (at rest) | 240 | 1,200 | **0** | **0** | 8.336 | 9.580 | 10.581 | `true` |
| `rail-live` (synthetic pointer walk) | 30 | 370 | **2,504** | **1,534** | 8.335 | 9.664 | 10.843 | `true` |

At rest, neither live rail icons nor quota rings requested a single animation frame over `1,200`
measured frames, while `rail-live` confirms the same counters register live frame requests when the
pointer traverses the rail and quota rings. (In the shorter `30`-warmup `idle.json`,
`iconFramesAsked = 39` and `ringFramesAsked = 0` capture the tail of the startup status-bar motion
that settles before frame `240`.)

## Sublayer 4G action-to-paint, isolated persistence write, and 12E distribution limits

### Action-to-paint (`choices`, P11)

Measured in the release `appearance-preview` and `appearance-apply` runs (`1,170` measured frames,
`149` warm choices each, exceeding the `>= 100` warm observation floor). The first cold choice is
reported separately from the warm percentiles per P11.

| Scenario | Warm `count` | Cold `firstMs` (ms) | Warm P50 (ms) | Warm P95 (ms) | Limit P95 (ms) | Warm P99 (ms) | `choices.passed` |
|---|---:|---:|---:|---:|---:|---:|:---:|
| `appearance-preview` | 149 | 61.154 | 8.948 | **12.694** | 100.0 | 19.863 | `true` |
| `appearance-apply` | 149 | 107.506 | 20.342 | **30.420** | 250.0 | 60.928 | `true` |

### Isolated SQLite persistence write (`ui.appearance`)

To isolate the disk-commit cost of `PersistenceService::set_ui_preference` from full UI re-render
and presentation, a disposable V117 database (`ikore.db`, `MAX(version) = 117`,
`PRAGMA user_version = 1`) was initialized by launching the release `ikore.exe` against an isolated
`IKORE_DATA_DIR` (`exitCode = 0`, offline) and then probed via Python `sqlite3` (`3.50.4`) in
autocommit mode (`isolation_level = None`, matching `rusqlite::Connection::execute`) using the exact
connection policy from [`crates/ikore-terminal/src/history.rs`](../crates/ikore-terminal/src/history.rs)
and SQL from [`crates/ikore-core/src/persistence_service.rs`](../crates/ikore-core/src/persistence_service.rs):

- **PRAGMAs:** `journal_mode=wal`, `foreign_keys=ON` (`1`), `busy_timeout=5000`,
  `journal_size_limit=67108864`, `synchronous=FULL` (`2`).
- **SQL:** `INSERT INTO runtime_settings (key, value, updated_at) VALUES (?1, ?2, ?3) ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at`
  on key `ui.appearance`, alternating real compact JSON records (`schemaVersion = 1`) across
  `ikore-default` and `compact` in `dark` and `light` modes (`5` warmup writes + `120` measured writes;
  artifact `<repo>/target/visual-qa/13-final-26b59a6/latency/appearance-write-isolated.json`).

| Metric | Value |
|---|---:|
| Schema / format | Migration `V117`, `user_version = 1`, WAL + `synchronous = FULL` |
| Warmup / measured writes | `5` / `120` |
| Min | `0.782 ms` |
| **P50** | **`0.841 ms`** |
| **P95** | **`0.981 ms`** |
| **P99** | **`1.198 ms`** |
| Max | `3.188 ms` |

This isolated SQLite write (`P95 = 0.981 ms`) is strictly distinct from the in-app end-to-end
`appearance-apply` `choices` measurement (`P95 = 30.420 ms`), which covers UI action dispatch,
async SQLite commit before visual swap, full-window profile/typeface restyling, and GPUI frame
presentation.

### 12E distribution limits check

Checked against the embedded font baseline in [f28-4g-fonts-validation-2026-12-26.md](f28-4g-fonts-validation-2026-12-26.md),
the Settings baseline in [f28-4g-settings-validation-2026-12-26.md](f28-4g-settings-validation-2026-12-26.md),
and the typeface manifest in [`crates/ikore-ui/assets/fonts/README.md`](../crates/ikore-ui/assets/fonts/README.md).

| Dimension | Measured on `26b59a6` | 12E / 12F reference | Status |
|---|---|---|---|
| Embedded typeface families | `12` families across `11` directories (`geist/` holds `Geist` + `Geist Mono`) | `12` families (12E) | Exact match |
| Embedded font files | `51` `.ttf` files | `51` files (12E) | Exact match |
| Embedded font payload | `10,997,596` bytes (`10.49 MiB` / `11.00 MB`) | `10,997,596` bytes (12E) | Exact match |
| Embedded `OFL.txt` notices | `11` files (`1` per directory) | `11` notices (12E) | Exact match |
| Release binary (`ikore.exe`) | `86,618,624` bytes (`86.62 MB` decimal / `82.61 MiB`) | `86.11 MB` decimal in 12E (`+11.06 MB` vs `75.05 MB` pre-4G) | `+0.51 MB` across 12F–12I |
| Compressed binary (`ZIP_DEFLATED`) | `34,336,825` bytes (`34.34 MB` decimal / `32.75 MiB`) | `34.12 MB` decimal in 12E (`+5.15 MB` vs `28.97 MB` pre-4G) | `+0.22 MB` across 12F–12I |
| Private memory — `idle` | P50 `174.14 MiB` (`182.60 MB`), P95 `174.16 MiB` (`182.62 MB`) | 12E median `276.5 MB` (active screens) | Within budget |
| Private memory — `appearance-preview` | P50 `266.75 MiB` (`279.71 MB`), P95 `267.01 MiB` (`279.98 MB`) | 12F `252–322 MB` | Within budget |
| Private memory — `appearance-apply` | P50 `228.64 MiB` (`239.75 MB`), P95 `282.11 MiB` (`295.82 MB`) | 12F `311–315 MB` | Within budget |

Open packaging and distribution caveats retained unchanged:

- **Typeface and icon notices ([`f28-open-items.md`](f28-open-items.md), item 5):** the 11 SIL OFL
  1.1 `OFL.txt` files and Lucide notices are in the repository, but there is no installer or
  in-app license viewer yet; they must accompany any binary-only release.
- **Upstream GPUI legal hold (`zed-55470`):** `supply-chain.json` keeps `distributionAllowed = false`
  for binary distribution until an explicit maintainer release decision is recorded.

## Still pending before final merge to `main`

This closing report covers the Stage 7 gate and the `ADR-039` / `4F` / `4G` release latency and
persistence verification on `26b59a6`. The following steps remain before merging `feat/f28-camada-4`
into `main`:

1. Final `scripts/test-tier.ps1 -Tier full` run on the post-report `feat/f28-camada-4` HEAD;
2. End-to-end integrated Journeys 1–4 (including the `4F` extension and separate-process `4G`
   persistence reopening) against the running desktop app;
3. Final 4-quadrant visual capture (`scripts/capture-ui-visual.ps1`) on the final HEAD;
4. Final closing pull request from `feat/f28-camada-4` to `main`.
