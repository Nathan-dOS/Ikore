# Test database retention and integration binary consolidation

**Awaiting review.** The Windows full tier passed. Controlled Linux
reruns passed on the base and candidate with no retries. Consolidation
reduced disk and build costs. Execution time was similar, while summed
RSS increased and proportional memory fell during Linux tests. The
guest clock still requires isolation for repeatable future runs.
There is no release build, UI, production database or migration change
in this patch.

## Revision and scope

- Base and local integration ref `perf/otimizacao-tamanho` at
  `dd73229ca24cb92bde82ac21574af936081d3931` (merged #135, main CI run
  52588495666 succeeded). The remote integration ref was absent. The local
  candidate on `perf/opt-01-tests-and-disk` has no commit or hosted CI.
- Measured input digest `ade2f9fc837ef5b71bae7ed9c07168c1f7e98b7c4cbbe7a8504f4d0a99e8c854`.
  SHA-256 over sorted relative paths, each followed by NUL and the binary
  SHA-256 of its LF-normalized contents. Inputs are the 77 Rust files in the
  three new directories, the template module, nextest config, testing guide
  and agent guide. All 81 matched the Linux source archive. This report
  is excluded.
- A successful rename triggers a single directory scan. Cache hits skip it.
  Only the checkout's canonical debug or release template directory is
  eligible. Shared temporary storage and custom targets are left alone.
  Keep the current key and newest other database with their sidecars.
  Delete only recognized files older than 600 seconds, including abandoned
  PID/UUID builds. Future timestamps, missing metadata and sharing failures
  are conservative skips. Active copies never depend on deletion success.
  No space saving is assumed for an existing cache with just one key.
- Two new unit tests cover a missing directory, a foreign root, five old
  databases, sidecars, two stale builds, the exact boundary, recent and
  future files, unrelated files, 100 recent keys and publication with a
  read-only orphan held exclusively on Windows. Existing tests check service
  initialization, schema, history and preservation of existing data.
- The group choice used the maximum test time in the base and intermediate
  Windows JUnit reports and a subprocess audit. Four modules were below
  two seconds in both runs. The source scan in `reserved_exchange_kinds`
  took 0.279 and 15.319 seconds. It stays capped. The CLI target keeps
  its original test names. Other modules gain a prefix. The two child
  probes launched with `--exact` now use that prefix too. No assertions
  were removed or weakened.

## Inventory and routing

| Inventory | Base | Candidate |
|---|---:|---:|
| Test-support integration targets | 75 | 3 |
| Windows nextest binaries in the workspace | 111 | 39 |
| Windows human output lines | 4,890 | 4,823 |
| Windows selected / ignored | 4,789 / 34 | 4,791 / 34 |
| Windows integration selected / ignored | 403 / 15 | 403 / 15 |
| Linux headless binaries | 109 | 37 |
| Linux headless selected / ignored | 3,370 / 27 | 3,372 / 27 |
| Linux integration selected / ignored | 366 / 11 | 366 / 11 |

The human list omits ignored tests and empty headers. Compared multisets of
(binary ID, full test path, ignore flag, kind) from JSON with
`--run-ignored all` in list mode only. Each old identity maps exactly once.
Zero missing or duplicate identities on either system. The only additions
are the two template tests. Both Windows human lists match the non-ignored
JSON identities. SHA-256 of the human lists saved under
`target/opt-01-tests-{before,after}.txt` in order:

```text
0a877cb775738755aa205a64182721aeb0ee66e76dea528d9025bb7b60f0f3bb
94082da787bf2f59b7a810825cd1bab3568e558990922b814e2c93c5631376fc
```

Actual Windows slices each select 1,597 tests. Their multiset union is the
entire selected list, with 134, 135 and 134 integration tests. Only slice 1
schedules doctests. Group inspection selected 17 CLI tests at two workers
before 368 large tests at four. The remaining 18 use the default pool.
The fast profile selected zero integration tests. The slow-list dry run
proposed 120 entries and retained the package exclusion. The generated
section was left unchanged.

## Windows measurements

Windows 11 Home 10.0.26300, Core Ultra 7 258V, 8 logical CPUs, 32 GB class,
AC power, Balanced, Arc 140V driver 32.0.101.9175, 2880 x 1800 at 120 Hz.
Rust 1.98.0, nextest 0.9.152, four workers. Builds and runs were serial.
No other project build was scheduled. The machine was not free of OS
background activity. Five-second CPU readings before the warm runs ranged
from 19.3% to 34.3%. Small differences are inconclusive.

| Same point in the build | Base | Candidate | Change |
|---|---:|---:|---:|
| Empty debug tree to human list, wall s | 706.964 | 522.086 | -26.15% |
| Cargo test profile build, s | 646 | 507 | -139 |
| Debug file lengths after list, bytes | 40,084,235,452 | 21,991,399,345 | -45.14% |
| deps EXE / PDB after list | 114 / 154 | 42 / 82 | -72 each |
| Debug file lengths after full, bytes | 43,785,661,850 | 25,391,314,929 | -42.01% |
| deps EXE / PDB after full | 114 / 188 | 42 / 116 | -72 each |
| Full tier wall s | 1,936.132 | 1,928.327 | -0.40% |
| Full tier job CPU s | 6,031.984 | 6,103.563 | +1.19% |
| Full tier peak job commit, bytes | 10,634,166,272 | 10,555,990,016 | -0.74% |

Each build started with an empty debug tree and populated Cargo sources.
File lengths count hard links by name. They do not measure physical disk
allocation. These are single build observations, with uncontrolled OS page
caches. The full tier includes fmt, boundaries, Clippy, nextest and doctests.
After the separate Sky gate the candidate debug tree reached 31,616,946,580
bytes. Do not compare that with the earlier full-tier checkpoint. Even the
25.39 GB checkpoint exceeds the future 15 GB whole-target ceiling.

### Alternating warm runs

Used the saved Cargo and binary metadata and corresponding nextest config
for each build. Remapped the base target after moving its debug directory.
Ran base then candidate three times without compiling. Windows Job Object
accounting covers the runner and descendants including exited processes.
Peak job commit measures committed memory, not resident working set.
The timer includes discovery. The nextest summary excludes discovery.

| Run | Wall s | Nextest s | CPU s | Peak commit bytes |
|---|---:|---:|---:|---:|
| Base 1 | 1756.239 | 1700.120 | 5093.844 | 1190662144 |
| Candidate 1 | 1700.480 | 1699.105 | 5136.375 | 1125818368 |
| Base 2 | 1688.493 | 1686.479 | 5165.812 | 1174843392 |
| Candidate 2 | 1695.751 | 1694.898 | 5195.672 | 1183125504 |
| Base 3 | 1679.850 | 1677.517 | 5195.938 | 1196064768 |
| Candidate 3 | 1670.178 | 1669.000 | 5196.344 | 1107628032 |

Median wall time rose 7.258 s (+0.43%), CPU rose 29.859 s (+0.58%) and
peak commit fell 64,843,776 bytes (-5.45%). The candidate runs two extra
tests including a fresh migration. The first base discovery was unusually
slow. No reliable warm speedup or CPU saving is established. Candidate 2
retried a CLI fixture after a process resume error. The strict rerun passed.

## Linux headless

Docker on WSL2 6.6.87.2, 8 CPUs, 16,496,410,624 bytes available to the VM,
no extra CPU or memory quota. Image ID
`sha256:2a905084c869ad5a972fe7f746339e5bad121016f1688b10818a38e13722330c`.
Separate source snapshots and targets. Used locked dependencies, offline
test runs, no external network, executable 768 MiB temporary filesystem,
debug info and incremental compilation disabled. Four nextest workers on
both sides instead of the hosted job's three. Flaky results fail the run.
No graphical session was qualified. Headless results give no evidence
about animations, startup, accessibility or application RAM.

| Build metric | Base | Candidate |
|---|---:|---:|
| Check profile, s | 113 | 89 |
| Test profile, s | 168 | 143 |
| Debug apparent bytes before first run, du -sb | 11641598944 | 3865549870 |
| Debug apparent bytes after tests, du -sb | 11645334496 | 3869285422 |

The apparent-size reduction was 7,776,049,074 bytes. Both builds passed
check and doctests. Complete retry-free nextest runs passed 3,370 and 3,372
tests respectively. The first candidate warm-up failed on a clarification
account link, then passed all five strict stress iterations and a full rerun.

### Clock-controlled rerun on 2026-12-30

**All gates passed in both controlled windows.** The two snapshots still
matched the original archives byte for byte (3,063 and 3,065 files). The
candidate input digest above is unchanged. All six independent rebuilds
reproduced their side's complete Linux inventory, including ignored tests.

In the first window the observer detected nine steps over 100 ms in
65 seconds before pausing Ubuntu's WSL time synchronization service.
With the service paused it observed zero in the 100-second preflight
and 65-second postflight. The service was started again and verified
active, running and enabled. Four steps over 100 ms returned in the next
65 seconds, including a 16.67-second reversal. In the second window the
same preflight and postflight passed. The service was again restored
and verified before stopping the initially idle Docker Desktop instance.
No persistent service setting or Windows time setting was changed.
This procedure controlled the test window only. The host clock conflict
remains relevant to future WSL runs.

The observer compared wall time to monotonic time approximately every
50 ms. It recorded no steps over 100 ms during 60,339 in-command observations
in the first window or 76,173 in the second. Largest steps were 4.106 ms
and 16.977 ms, respectively. Total offset ranges within any one command
were at most 25.042 ms and 27.753 ms. All durations use monotonic time.

- Repeated checks and doctests passed on both versions. One initial check
  reused more build artifacts than the other. Use the clean series below
  for compilation comparisons.
- Ran the ten previously unstable Linux cases with
  `cargo nextest-headless --profile strict --stress-count 3 -E '<filter>'`.
  All 60 executions passed without retries. The selection included Canvas
  CLI, companion CLI usage, scope escalation, both composition failures,
  both qualified Cargo checks, shared Cargo build, architecture rules and
  Forge triage. Exact names are listed below.
- One complete warm-up per version, three alternating warm pairs and
  three alternating clean-build pairs passed. Each of the 14 runs had
  3,370 base or 3,372 candidate tests and 27 ignored. No retries, failures
  or provider calls. The fail-on-flaky setting remained in force.
- Each process sample sums RSS, PSS and private clean plus private dirty
  pages from Linux smaps rollups. These are sampled peaks at potentially
  different instants. They exclude the sampler. Cgroup CPU and block I/O
  include the sampler. CPU seconds include work across cores. Disk values
  use decimal units where converted. Page cache and delayed writes affect
  block I/O, so zero block reads does not mean zero file access.

#### Warm execution, one-second process samples

| Run | Wall s | CPU s | Peak RSS B | Peak PSS B | Peak private B | Block read / written B | Largest clock step ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Base 1 | 362.149 | 1432.939 | 453935104 | 444167168 | 441376768 | 1138688 / 434176 | 2.810 |
| Candidate 1 | 370.403 | 1471.330 | 515510272 | 299875328 | 222957568 | 262144 / 438272 | 2.327 |
| Base 2 | 382.491 | 1522.194 | 498413568 | 444339200 | 441507840 | 733184 / 434176 | 4.106 |
| Candidate 2 | 364.164 | 1436.582 | 515936256 | 302912512 | 225648640 | 0 / 434176 | 3.192 |
| Base 3 | 354.208 | 1392.951 | 463728640 | 400813056 | 398114816 | 131072 / 434176 | 2.073 |
| Candidate 3 | 358.229 | 1412.350 | 539095040 | 340909056 | 221253632 | 0 / 434176 | 2.427 |

Median wall time changed from 362.149 to 364.164 s (+0.56%). The paired
differences were +8.254, -18.327 and +4.021 s. Median CPU changed from
1,432.939 to 1,436.582 s (+0.25%). Median throughput was 9.31 versus
9.26 tests/s. Neither time nor CPU shows a consistent direction across
pairs. Median peak summed RSS grew 11.26%, while peak PSS fell 31.80%
and peak private memory fell 49.49%. The median cgroup memory peak was
300,179,456 versus 305,000,448 bytes (+1.61%) with overlapping ranges.
Cgroup charging can exclude pages already cached by another container.

#### Independent clean builds, 250 ms process sampling interval

A fresh disposable container per run extracted the corresponding archive
to the same in-container path. Each started with no target directory, an
offline populated registry and identical build flags. Order within each run:

```sh
cargo check-headless
cargo nextest list --locked --workspace --exclude ikore-app --exclude ikore-ui --run-ignored all --message-format json
cargo doctest-headless
du -sb target/debug
cargo nextest-headless
du -sb target/debug
```

The list step compiles the test binaries and enumerates their tests.
The total is the sum of the four Cargo invocations, excluding container
provisioning, archive extraction and disk inventory. The test column
measures execution after compilation. All commands exited zero.

| Run | Check s | Compile/list s | Docs s | Tests s | Total s | Total CPU s | Debug bytes after tests |
|---|---:|---:|---:|---:|---:|---:|---:|
| Base 1 | 93.539 | 177.733 | 8.981 | 362.966 | 643.219 | 2834.413 | 11645478208 |
| Candidate 1 | 96.109 | 151.491 | 8.630 | 379.685 | 635.915 | 2705.676 | 3869395380 |
| Base 2 | 94.005 | 189.244 | 9.142 | 362.260 | 654.651 | 2850.195 | 11645486400 |
| Candidate 2 | 94.705 | 156.500 | 8.576 | 365.186 | 624.967 | 2650.761 | 3869403572 |
| Base 3 | 96.301 | 190.994 | 9.692 | 368.209 | 665.196 | 2975.564 | 11645478208 |
| Candidate 3 | 94.208 | 147.562 | 8.357 | 361.365 | 611.492 | 2601.932 | 3869399476 |

| Run and phase | CPU s | Peak RSS B | Peak PSS B | Peak private B | Block read / written B |
|---|---:|---:|---:|---:|---:|
| Base 1 compile/list | 995.377 | 10353086464 | 8238382080 | 7961595904 | 282218496 / 10431971328 |
| Base 1 tests | 1390.083 | 526774272 | 409951232 | 407228416 | 940863488 / 592015360 |
| Candidate 1 compile/list | 759.087 | 8829812736 | 8406853632 | 8131993600 | 3162112 / 2780512256 |
| Candidate 1 tests | 1474.030 | 533970944 | 309165056 | 230830080 | 0 / 286576640 |
| Base 2 compile/list | 976.772 | 10814435328 | 8324343808 | 8079474688 | 241127424 / 10408857600 |
| Base 2 tests | 1417.966 | 527482880 | 444801024 | 442040320 | 887361536 / 285028352 |
| Candidate 2 compile/list | 785.786 | 8843374592 | 8432600064 | 8157921280 | 8192 / 2803912704 |
| Candidate 2 tests | 1403.275 | 599646208 | 371618816 | 293040128 | 0 / 648335360 |
| Base 3 compile/list | 1072.878 | 11119820800 | 8436294656 | 8060579840 | 242835456 / 10644221952 |
| Base 3 tests | 1421.662 | 466206720 | 434780160 | 431988736 | 935202816 / 583266304 |
| Candidate 3 compile/list | 744.242 | 8880513024 | 8464179200 | 8187244544 | 978944 / 2728792064 |
| Candidate 3 tests | 1398.651 | 612552704 | 343936000 | 226914304 | 0 / 726720512 |

Median clean total fell from 654.651 to 624.967 s (-4.53%) and CPU
from 2,850.195 to 2,650.761 s (-7.00%). Compile/list wall time fell
19.95% and CPU fell 23.74%. Compile/list peak summed RSS fell 18.23%,
but peak PSS rose 1.30% and private memory rose 1.21%. This is a small
build memory cost to monitor. Median apparent disk use after the tests
fell from 11,645,478,208 to 3,869,399,476 bytes (-66.77%).
Test execution alone changed by +0.61% wall and -1.04% CPU.

The extra sampling confirmed the RSS increase during testing (+13.83%),
alongside lower PSS (-20.89%) and private memory (-46.57%). Since RSS
counts each mapped page in every process, it overstates the physical
cost of concurrent processes using the same binary. For example, in
candidate run 2 the test executable mappings in a follow-up smaps scan
accounted for 312,606,720 RSS bytes, including 289,038,336 shared clean
bytes, and 99,230,720 PSS bytes. The corresponding base scan showed
175,181,824 RSS and 80,212,992 PSS bytes. The scans follow a high RSS
sample and are not atomic. Sharing explains a substantial part of the
difference. Do not interpret the RSS sum as unique memory, or claim
that every memory metric improved. Keep both measures in later reviews.

#### Previously unstable tests repeated in strict mode

The filter joined one `test(name)` predicate per line with OR. Each
iteration selected exactly ten tests on each revision.

```text
a_revision_after_the_grant_supersedes_the_request
canvas_cli_offer_requires_consent_and_publishes_one_localized_drawing_on_all_backends
companion_cli_uses_existing_cli_auth_without_hvc_credentials_and_persists_only_text
a_worker_diagnosed_contract_conflict_parks_with_gated_targets_and_supersedes_on_revision
clarification_rounds_open_a_fresh_allowance_and_keep_the_specification_repair
qualified_cargo_distinguishes_code_test_and_input_mutation_failures
qualified_cargo_executes_a_real_offline_workspace_and_rejects_missing_preparation
at_the_close_a_delivery_inside_the_exception_finds_nothing_and_one_beyond_finds_it
a_changed_decision_or_a_new_revision_needs_a_new_triage
two_agents_share_cargo_build
```

### Original diagnostic pairs with an unstable clock

The following runs are preserved for diagnosis and excluded from the
controlled comparison above.

Monotonic wall time, cgroup CPU including the monitor, and summed process
RSS and PSS peaks from one-second smaps samples. RSS can double-count
shared memory. Sampling can miss short peaks. Block I/O includes filesystem
cache effects. The first pair after restarting Docker had colder page
caches. A 50 ms observer measured changes over 100 ms in the offset of
wall time relative to the monotonic clock.

| Run | Wall s | CPU s | Peak RSS bytes | Peak PSS bytes | Read / written bytes | Clock jumps | Exit |
|---|---:|---:|---:|---:|---:|---:|---:|
| Base 1 | 343.496 | 1391.997 | 459476992 | 389552128 | 4140867584 / 1626112 | 22 | 0 |
| Candidate 1 | 342.082 | 1400.339 | 514265088 | 304385024 | 744398848 / 1122304 | 24 | 100 |
| Base 2 | 334.277 | 1371.955 | 468910080 | 440097792 | 401408 / 434176 | 23 | 0 |
| Candidate 2 | 338.462 | 1392.676 | 609525760 | 377402368 | 0 / 434176 | 22 | 0 |
| Base 3 | 335.124 | 1382.816 | 457981952 | 390712320 | 7352320 / 434176 | 22 | 100 |
| Candidate 3 | 344.606 | 1407.912 | 517132288 | 301928448 | 253952 / 434176 | 22 | 100 |

Diagnostic medians changed by +2.08% wall, +1.27% CPU, +12.55% RSS and
-22.10% PSS. These are **not acceptance measurements**. The guest clock
moved backward by over 14 seconds and forward by about 17 seconds even
after restarting Docker. Two base tests explicitly rejected a finish time
earlier than the start. This does not establish the cause of every failure.
The controlled comparison above supersedes these initial measurements.

The three failed samples had retries in Forge triage, Canvas CLI and
composition revision ordering respectively. Separate runs also exposed
scope escalation, architecture rules, CLI usage and Cargo fixture failures
on the base. The Canvas assertion failed even in strict runs on both
versions. Later strict repetitions passed. An extra base run failed two
Cargo checks on reversed timestamps. Both passed three strict iterations.
The last initial candidate run passed 3,372 without retries in 339.022 nextest
seconds but still had 22 clock jumps. Earlier measurements with a different
sampling interval or an interrupted process sampler were excluded.

## Verification and recovery

All Windows commands below passed on the corrected patch. Use PowerShell 7
for the script checks. Windows PowerShell 5.1 lacks the JSON hashtable option
used by the CI result checker.

```powershell
$env:NEXTEST_TEST_THREADS = '4'
cargo nextest list --locked --workspace --message-format human
cargo nextest list --locked --workspace --run-ignored all --message-format json
cargo nextest show-config test-groups --locked --workspace
cargo fmt --all -- --check
./scripts/check-gpui-structure.ps1
./scripts/check-crate-boundaries.ps1
./scripts/tests/ci-required-tests.ps1
./scripts/tests/gate-speed-tests.ps1
./scripts/tests/test-tier-partition-tests.ps1
./scripts/tests/latency-verdict-tests.ps1
cargo clippy --workspace --all-targets --locked -- -D warnings
./scripts/sky-red.ps1 -GreenSlices '4.0,4a,4b,4c,4d,4e,4f,4g,4h,4i' -FrozenBase aa74df498a0a6fe67df91129745203e536c57003 -TodoBaseline scripts/sky-red-todo-baseline.json
./scripts/test-tier.ps1 -Tier full
foreach ($n in 1..3) {
    ./scripts/test-tier.ps1 -Tier full -TestsOnly -ListOnly -Partition "$n/3"
    cargo nextest list --locked --workspace --partition "slice:$n/3"
}
./scripts/update-slow-tests.ps1 -DryRun
```

- Initial test-only compile failed with missing cleanup and seed helpers
  as expected. The retention-only full tier passed 4,791 with two retries.
  All five database tests and both retried charge cases passed strict runs.
- Clippy initially rejected an unquoted command. A cold rebuild hit Windows
  error 1455. After stopping idle Docker, the clean rebuild succeeded.
  Two child tests failed three attempts because the old exact selectors
  matched zero tests. Qualified both names and verified actual file effects.
  Final full tier passed 4,791 with no retries and doctests passed.
  The combined strict selection passed 14/14 including the prior retries.
- Script checks passed 12 CI cases, 27 speed scenarios, six latency cases
  and the three-slice plan. Sky passed 117/117 with zero frozen differences,
  missing tests, extra tests, static violations or baseline mismatches.
- Linux commands were `cargo check-headless`, `cargo nextest-headless` and
  `cargo doctest-headless`. Use `--profile strict` for reproduction.
  The clock-controlled pairs above complete the repeatability check.
  Keep ignored provider tests excluded. Recheck startup and frame metrics
  in the separate application baseline. This change affects test tooling.
- Roll back by reversing the mapping below and restoring the base template,
  nextest configuration and guides together. Previously deleted stale test
  templates can be regenerated. No production data migration is involved.

## Exact integration module map

All paths are relative to `crates/ikore-test-support/tests/`. For a row
named `x` the old file was `x.rs` and its binary was `ikore-test-support::x`.
The new binary ID uses the directory name. Prefix each old test path with
`x::` except for the CLI row, whose test paths are unchanged. Counts include
ignored tests. The shared harness and nested qualification file stayed in place.

| Old target | New file | Windows | Linux |
|---|---|---:|---:|
| `antigravity_live_pulsation` | `integration_large/antigravity_live_pulsation.rs` | 2 | 2 |
| `attestation` | `integration_large/attestation.rs` | 3 | 3 |
| `brownfield_bf5` | `integration_large/brownfield_bf5.rs` | 1 | 1 |
| `canvas` | `integration_fast/canvas.rs` | 2 | 2 |
| `canvas_semantics` | `integration_fast/canvas_semantics.rs` | 6 | 6 |
| `cli_executor` | `cli_executor/main.rs` | 23 | 22 |
| `cli_validation_gate` | `integration_large/cli_validation_gate.rs` | 3 | 3 |
| `composition_benchmark` | `integration_large/composition_benchmark.rs` | 2 | 2 |
| `composition_cargo` | `integration_large/composition_cargo.rs` | 4 | 4 |
| `composition_checks` | `integration_large/composition_checks.rs` | 6 | 6 |
| `composition_cli` | `integration_large/composition_cli.rs` | 2 | 2 |
| `composition_failures` | `integration_large/composition_failures.rs` | 7 | 7 |
| `composition_parallel` | `integration_large/composition_parallel.rs` | 3 | 3 |
| `composition_path_confirmation` | `integration_large/composition_path_confirmation.rs` | 4 | 4 |
| `composition_pipeline` | `integration_large/composition_pipeline.rs` | 1 | 1 |
| `composition_recipes` | `integration_large/composition_recipes.rs` | 3 | 3 |
| `composition_recovery_context` | `integration_large/composition_recovery_context.rs` | 2 | 2 |
| `composition_review` | `integration_large/composition_review.rs` | 8 | 8 |
| `composition_units` | `integration_large/composition_units.rs` | 6 | 6 |
| `composition_validation` | `integration_large/composition_validation.rs` | 7 | 6 |
| `coordination_upgrade` | `integration_large/coordination_upgrade.rs` | 2 | 2 |
| `corrective_retry` | `integration_large/corrective_retry.rs` | 1 | 1 |
| `custom_pipelines` | `integration_large/custom_pipelines.rs` | 13 | 8 |
| `execution_mandate` | `integration_large/execution_mandate.rs` | 4 | 4 |
| `f28_4b_usage_proof` | `integration_large/f28_4b_usage_proof.rs` | 2 | 2 |
| `f28_architecture_close_e2e` | `integration_large/f28_architecture_close_e2e.rs` | 1 | 1 |
| `f28_bench_claude_rehearsal` | `integration_large/f28_bench_claude_rehearsal.rs` | 2 | 0 |
| `f28_bench_smoke` | `integration_large/f28_bench_smoke.rs` | 8 | 0 |
| `f28_create_feature_e2e` | `integration_large/f28_create_feature_e2e.rs` | 9 | 5 |
| `f28_create_feature_prumo_upgrade` | `integration_large/f28_create_feature_prumo_upgrade.rs` | 2 | 2 |
| `f28_create_feature_stories_upgrade` | `integration_large/f28_create_feature_stories_upgrade.rs` | 3 | 3 |
| `f28_create_feature_upgrade` | `integration_large/f28_create_feature_upgrade.rs` | 2 | 2 |
| `f28_default_pipelines_e2e` | `integration_large/f28_default_pipelines_e2e.rs` | 5 | 0 |
| `f28_default_pipelines_upgrade` | `integration_large/f28_default_pipelines_upgrade.rs` | 2 | 2 |
| `f28_edit_and_approve` | `integration_large/f28_edit_and_approve.rs` | 4 | 4 |
| `f28_implementation_loop` | `integration_large/f28_implementation_loop.rs` | 5 | 5 |
| `f28_layer3_upgrade` | `integration_large/f28_layer3_upgrade.rs` | 6 | 6 |
| `f28_notes_v4_upgrade` | `integration_large/f28_notes_v4_upgrade.rs` | 2 | 2 |
| `f28_offline_limits` | `integration_large/f28_offline_limits.rs` | 6 | 4 |
| `f28_pipeline_actions_e2e` | `integration_large/f28_pipeline_actions_e2e.rs` | 6 | 4 |
| `f28_pipeline_calls_e2e` | `integration_large/f28_pipeline_calls_e2e.rs` | 11 | 11 |
| `f28_pipeline_files_e2e` | `integration_large/f28_pipeline_files_e2e.rs` | 3 | 1 |
| `f28_pipeline_loop_e2e` | `integration_large/f28_pipeline_loop_e2e.rs` | 6 | 3 |
| `f28_pipeline_schedule_e2e` | `integration_large/f28_pipeline_schedule_e2e.rs` | 4 | 4 |
| `f28_quota_request_upgrade` | `integration_large/f28_quota_request_upgrade.rs` | 2 | 2 |
| `f28_quota_usage_request_e2e` | `integration_large/f28_quota_usage_request_e2e.rs` | 4 | 4 |
| `git_host` | `integration_large/git_host.rs` | 15 | 14 |
| `host_lifecycle` | `integration_large/host_lifecycle.rs` | 16 | 16 |
| `host_toolbox` | `integration_large/host_toolbox.rs` | 5 | 5 |
| `layer2_review_fixes_e2e` | `integration_large/layer2_review_fixes_e2e.rs` | 15 | 15 |
| `learning_worker` | `integration_large/learning_worker.rs` | 2 | 2 |
| `mediated_writes` | `integration_large/mediated_writes.rs` | 22 | 21 |
| `orchestration_baseline` | `integration_fast/orchestration_baseline.rs` | 9 | 9 |
| `permissions_subagents_mcp_e2e` | `integration_large/permissions_subagents_mcp_e2e.rs` | 5 | 5 |
| `preparation_workflow` | `integration_large/preparation_workflow.rs` | 2 | 2 |
| `prompt_input_inventory` | `integration_large/prompt_input_inventory.rs` | 9 | 9 |
| `pulsation_m5` | `integration_large/pulsation_m5.rs` | 3 | 3 |
| `quota_fallback_e2e` | `integration_large/quota_fallback_e2e.rs` | 5 | 5 |
| `reserved_exchange_kinds` | `integration_large/reserved_exchange_kinds.rs` | 1 | 1 |
| `review_brief` | `integration_large/review_brief.rs` | 7 | 7 |
| `scope_escalation` | `integration_large/scope_escalation.rs` | 6 | 6 |
| `serial_upgrade` | `integration_large/serial_upgrade.rs` | 44 | 44 |
| `serial_worker` | `integration_large/serial_worker.rs` | 1 | 1 |
| `stage_failure_checkpoint` | `integration_large/stage_failure_checkpoint.rs` | 2 | 2 |
| `stage_verifiers_e2e` | `integration_large/stage_verifiers_e2e.rs` | 8 | 8 |
| `terminal_host_integration` | `integration_large/terminal_host_integration.rs` | 3 | 3 |
| `thinking_budget_ab` | `integration_large/thinking_budget_ab.rs` | 1 | 1 |
| `token_usage` | `integration_large/token_usage.rs` | 3 | 3 |
| `tool_scope_ab` | `integration_large/tool_scope_ab.rs` | 1 | 1 |
| `trust_layers` | `integration_large/trust_layers.rs` | 4 | 4 |
| `unified_admission` | `integration_large/unified_admission.rs` | 2 | 1 |
| `unified_events_recording_fts5_e2e` | `integration_large/unified_events_recording_fts5_e2e.rs` | 12 | 12 |
| `voice_runtime` | `integration_large/voice_runtime.rs` | 3 | 0 |
| `workspace_flow` | `integration_fast/workspace_flow.rs` | 1 | 1 |
| `workspace_reading` | `integration_large/workspace_reading.rs` | 1 | 1 |
