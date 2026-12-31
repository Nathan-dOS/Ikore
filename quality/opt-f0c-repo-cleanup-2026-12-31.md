# Repository cleanup and feature isolation

2026-12-31 | Base `6f474c42a29441641abeb63ad987e34711a117f4` | Local candidate ready for review with known caveat

**Ready for review with known caveat.** The earlier [orphan Git child](#orphan-git-process-resolution) blocker was traced to Sky background watcher and rebuild teardown, fixed without touching `process_tree.rs`, and verified with an unassisted full suite (`0` leaks) and `GIT_TRACE2_EVENT` traces. The pre-existing intermittent [unexpected suspension count](#strict-process-checks) remains documented as a known caveat tracked in the next baseline and deferred to dedicated Windows process-control work.

The candidate reduces tracked content by 43,716,718 bytes. The desktop still opens, loads its database and passes all 19 visual scenarios. The warm Windows quality job ran faster locally. The measurements do not establish a change in user-perceived speed, memory demand or hosted CI duration.

## Scope and recovery

| Git content | Base bytes | Candidate bytes | Change in bytes |
| --- | ---: | ---: | ---: |
| Whole tree | 94,736,775 | 51,020,057 | -43,716,718 |
| Quality records | 40,599,110 | 1,995,455 | -38,603,655 |
| Third-party tree | 8,020,684 | 2,956,464 | -5,064,220 |
| Terminal fixtures (101) | 152,342 | 152,342 | 0 |

Counts use Git blob lengths per path, including this report and LF normalization of changed text. History and compressed transfer size are separate. Combined quality and third-party content remains 4,951,919 bytes. The retained library and existing Markdown alone exceed 4.5 MB. No runtime assets were traded for that target.

The candidate has 752 deletions, 55 edits and this new file. Its content digest excluding this report is `e90648cf1e1000630bff32a3fc6afd686bb4a9b030c40e1b6dd3a45686964a47`. For each sorted changed path, hash the UTF-8 path, NUL and binary SHA-256 of its LF-normalized contents into a single SHA-256 stream. Use empty contents for deletions.

- Scanned code, scripts, workflows and documentation for quality inputs before archiving 704 historical outputs (38,452,926 bytes). Kept all 219 existing Markdown files, including the open-items list, and nine referenced JSON files including the distribution policy. The host queue input lost only whitespace. Parsed values match. The historical correction command now writes to scratch space. Pinned 111 links to the original tree.
- Verified all 705 original entries, including the host queue input, against their files before removal or compaction. The local `target/archived-quality-2026-12.zip` is 4,386,026 bytes, SHA-256 `5173392d5a39d6b149c5c2e83ac727d9e01cfa613019710af27d5e2b1e6fcd7f`. Cleaning the build directory can remove it. Retrieve originals from the base revision if needed.
- [HVC-GPUI-012](../third_party/gpui/IKORE-PATCHES.md) removes 42 upstream development files under the seven documented paths. Parsed manifests match after dropping 30 example targets and one test target. Library sources, resources, license, build script, features, dependencies and development dependencies remain intact. See the [patch register](stage7-report.md).
- The five manifests no longer expose `quota-credential-collectors`. Removed the credential, endpoint and HTTP modules and the terminal's optional `zeroize` edge. Other consumers still use that crate. Stored source identifiers and old preferences remain readable without activating readers. Tests cover disabled switches, forced refresh, stale records, fallback, restart and offline behavior. Official CLI usage, local rollouts, run events and Settings remain available.
- Only the declaration and re-export referred to `HvcAssets`. The desktop uses `IkoreAssets`. The unused sidebar wrapper had no callers. Shell commands retain the active opening paths. Direct re-exports preserve the timeout, quota and catalog module paths. The parity ledger still feeds six tests, the views module contains navigation behavior and compatibility environment variables are still read. Keep these and unproven platform or design-token exceptions pending separate review.

## Windows quality and test isolation

Rust 1.98.0, nextest 0.9.152, Windows build 26300, Core Ultra 7 258V, Balanced power plan. Local runs used independent build directories and four test threads. The quality comparison used four build jobs and alternated order after a fresh build. It included the ordinary Windows quality commands after toolchain setup, from formatting through the last test. Sampled the process tree about every 200 ms. Summed working sets can count shared pages more than once and miss short peaks.

| Warm run | Base seconds | Candidate seconds | Base peak resident bytes | Candidate peak resident bytes |
| --- | ---: | ---: | ---: | ---: |
| 1 | 157.324 | 31.268 | 406,773,760 | 405,544,960 |
| 2 | 143.146 | 28.335 | 407,502,848 | 407,457,792 |
| 3 | 150.254 | 29.159 | 407,736,320 | 407,539,712 |
| Median | 150.254 | 29.159 | 407,502,848 | 407,457,792 |
| Sampling disabled | 146.264 | 28.195 | unavailable | unavailable |

Removing the duplicate terminal run should reduce warm work. Cache state or sampling could also change the result. The final step alone fell from a median 131.735 s to 10.587 s. The whole job saved 121.095 s locally (80.6%) and the direction held without sampling. The workspace still runs the terminal tests. Explicit rehearsal adds a separate compile and run for the opt-in graph. In the single cold pair the last step cost 207.923 vs 225.613 s, the job took 672.264 vs 621.694 s and resident peaks were 7,981,412,352 vs 7,971,401,728 bytes. Warm median peak private bytes were 309,686,272 vs 309,350,400. No cold-build or RAM benefit is established.

The [base workflow run](https://github.com/Nathan-dOS/Ikore/actions/runs/52866836010) took 2,088 s to CI Required. Windows quality took 1,094 s, including 672 s for terminal and 89 s for desktop. Release finished last. Attribute no hosted savings. Check the real job, cache, slowest dependency and required gate on the next pull request. Hosted candidate time and memory are unavailable locally.

`cargo metadata --locked --offline --no-deps --format-version 1` reported 12 workspace crates and no desktop `visual-qa` feature. The desktop check remains `cargo check --locked -p ikore-app --no-default-features --bins`. The required-job decision, shards, packaging, security and release controls are unchanged. The [feature checks](../docs/testing.md) show no override in the default workspace, isolated desktop or Sky graph. The explicit benchmark graph forwards it through core to terminal.

The default single-profile runner refuses before opening state or probing a CLI. The added CI command selects one offline opt-in rehearsal, checking effort, role selection, receipts and resumption. Initial discovery in the test reached an installed OpenCode executable. A fixture-only control reduced the probe from 18.961 s and 430,411,776 resident bytes to 9.430 s and 111,857,664 bytes. The test now puts fixtures for every built-in CLI first in the child's search path. A warm repeat took 10.743 s and 111,771,648 bytes. Product discovery is unchanged.

## Windows desktop

Built both default binaries with `cargo build --release --locked -p ikore-app`. The executable changed from 86,618,624 to 86,616,576 bytes, entirely in the raw code section. Executable-only ZIPs were 34,336,849 and 34,334,921 bytes. These omit the rest of an installation.

| Release measurement | Base | Candidate |
| --- | --- | --- |
| SHA-256 | `69b6a60e8808e2b5d9d57fc0c548be68b2f69d528da9dc853877aa24f49163f3` | `c3a2467dc32842fe5a6413bb9f884b46ec346838f53070ed8e5098b495a24f3a` |
| Window detection in ms | 964.86, 959.46, 931.93 | 1043.69, 896.29, 903.18 |
| Median private / resident bytes | 148,717,568 / 190,644,224 | 146,817,024 / 188,485,632 |
| Median process CPU seconds | 3.156 | 3.156 |

`smoke-windows.ps1` verified the window, isolated database and graceful shutdown. Three alternating pairs after warm-up used fresh directories, hidden launch and 10 ms handle polling. Process samples were taken five seconds after detection. Median detection was 959.46 vs 903.18 ms with overlapping ranges. First paint, usable input, sustained idle, child CPU and GPU memory remain unmeasured. The release measurements and visual captures preceded the `SkyApp` shutdown fix (which changed only `app_core` and `sky_host` teardown and tests, with no UI, drawing, asset or dependency edits); after that fix, `smoke-windows.ps1` passed on the freshly built debug `ikore.exe` (`gracefulShutdown: true`, exit 0).

Visible QA used environment variables, isolated release builds, Intel Arc 140V driver 32.0.101.9175 and a 2880 x 1800 display at 120 Hz. `benchmark-ui-latency.ps1 -EnforceThresholds` verified 1440 x 900 logical viewports, idle first, 400 samples or 1,200 for appearance, discarding 30. Both builds passed 19/19. Maximum P99 was 15.4568 vs 14.2646 ms (limit 16.67). Largest P95 excess over idle was 3.8938 vs 3.0752 ms (limit 4). Longest intervals were 26.7479 vs 22.5488 ms with zero over 50 ms.

| Repeated scenario | Base P99 in ms | Candidate P99 in ms |
| --- | --- | --- |
| Workspace | 11.9915, 12.3268, 11.9820 | 12.9437, 10.9191, 11.9318 |
| Apply appearance | 13.1717, 12.5072, 12.8201 | 13.3742, 12.8447, 13.1152 |
| Forge | 14.2981, 15.7052, 14.7977 | 14.3785, 15.3317, 14.6424 |

Short idle runs showed a 0.27 to 0.58 ms increase. Six alternating pairs with 240 warm-up and 1,200 retained intervals gave overlapping P99 ranges of 10.2077 to 10.5139 vs 10.2673 to 10.4999 ms. Neither build requested icon or ring frames in those samples. GPUI callbacks cannot establish display timing, input latency or a smoothness gain. Recheck appearance under the same load.

With process sampling every 100 ms, the median of the three Workspace run medians was 10.471% vs 9.314% of total CPU, 336,158,720 vs 336,207,872 resident bytes and 295,342,080 vs 295,452,672 private bytes. Forge median private bytes rose from 216,977,408 to 218,652,672. These short instrumented runs cannot establish a sustained change.

`capture-ui-visual.ps1` produced 48 pairs across six scenes, light and dark themes, normal and reduced motion and simulated 100% and 150% scales. All 16 icon and ring pairs matched pixel for pixel. Remaining RGB differences covered at most 0.157% of pixels per pair, including live times, counters and motion phase. The 200% attempt clipped the baseline viewport to 1440 x 882 and was excluded. Drawing, styling, motion and accessibility code did not change. These captures do not certify assistive technology behavior.

## Linux headless

Offline Docker on WSL2, eight CPUs and approximately 16.5 GB of memory. Ran `cargo check-headless`, `cargo nextest-headless --no-run`, `cargo nextest-headless` and `cargo doctest-headless` on both trees. Passed 3,372 with 27 skipped vs 3,357 with 25 skipped, plus seven doctests each. The test list delta is confined to quota (19 removed and four added). Subsequent fixture isolation and `SkyApp` teardown fixes (`app_core.rs`, `sky_host/*`, `git_tool/tests.rs`, `sky_ui.rs`) were verified on Windows; hosted Linux CI will re-run the headless suite on the pull request.

Execution after compilation took 765.970 vs 774.764 s, CPU 1,302.907 vs 1,241.475 s, sampled peak RSS 514,908,160 vs 517,718,016 bytes and peak PSS 302,988,288 vs 305,368,064 bytes. Read bytes were 59,162,624 vs 59,682,816 and writes 10,427,232,256 vs 10,926,870,528. Different test inventories and 52 clock discontinuities per run limit comparison.

Nine common strict quota cases passed in each warm pair. Wall times were 3.797/3.465, 4.093/3.791 and 3.818/5.067 s. Median CPU was 2.064/2.013 s, peak RSS 156,123,136/156,188,672 bytes, peak PSS 151,820,288/151,939,072 bytes and writes 27,897,856/27,410,432 bytes. Reads were zero. Two clock discontinuities affected one run. Without sampling the suite reported 5.226/5.336 s. No performance conclusion. The supported Linux path excludes desktop and UI. Graphical Linux remains unmeasured pending a supported desktop session.

## Validation and rollback

The prescribed gates exited zero after the orphan-Git fix, with the `ResumeThread` suspension count caveat preserved separately.

- `cargo fmt --all -- --check`, GPUI structure, crate boundaries and `scripts/tests/*` passed. On the final Windows PowerShell 5.1 shell without `pwsh`, `gate-speed-tests.ps1` (27 scenarios), `latency-verdict-tests.ps1` (6 cases) and `test-tier-partition-tests.ps1` passed fresh; `ci-required-tests.ps1` (63 cases, requires `pwsh` for `System.Text.Json.JsonDocument`) passed earlier on byte-identical `.github/workflows/ci.yml` (`d63ed820...`) and `scripts/check-ci-results.ps1`.
- Clippy with `-D warnings` passed for the locked desktop without defaults and the locked workspace with all targets. Separate locked all-target checks passed for test support with `bench-overrides` and `sky-baseline`.
- Supply-chain review passed technically for 553 packages. The existing policy still blocks binary distribution. Advisory audit reported zero vulnerabilities, 11 unmaintained, five unsound and five yanked warnings.
- Final unassisted `./scripts/test-tier.ps1 -Tier full` (four test threads) passed 4,778 tests with 32 skipped, zero leaks and seven doctests (`nextest` 2,428.9 s, doctests 35.7 s, total 2,524.85 s; zero `git.exe` processes running afterward). The two pre-existing load retries (`claude_sonnet_generation_rejects_haiku_output_and_terminates_the_process_tree` and `g3_real_cli_401_third_attempt_names_account_and_403_is_distinct_permission_denied`) passed 2/2 under `--profile strict` in 10.233 s. Keep the original assertions, failure history and slow-test policy.

## Strict process checks

An earlier full run after documentation alignment exited zero in 2,085.619 s (4,776 passed, 32 skipped, seven doctests, four retries). Git queue preservation and admission of 15 CLI fixtures encountered an unexpected thread suspension count. The synthetic authentication error returned a timeout twice. The pipeline hop limit test found missing node output once.

With four workers and zero retries, the first rerun of those four cases passed. The next failed in `unified_admission` during fixture startup (exit 100, leak warning). No surviving fixture or bridge was found at inspection. Both Git queue preservation and the 15-CLI case passed alone on each revision. The Windows test that deliberately injects a second suspension and checks refusal and confirmed exit also passed. A targeted strict run passed 34/34 quota, default benchmark refusal and process-tree cases.

Three alternating paired runs of the same four cases with `cargo nt --profile strict -E` yielded 4/4, 4/4 and 4/4 on the base vs 4/4, 3/4 and 4/4 on the candidate (12/12 base vs 11/12 candidate). In pair two the Git queue test failed with `ResumeThread returned suspend count 2, expected 1` (exit 100). See [the same Git symptom before this change](f28-4g-technical-validation-2026-12-28.md) and [known causes](../docs/testing.md#flaky-tests).

The process launcher (`process_tree.rs` and `process_tree_tests.rs`, SHA-256 unchanged), four test files and runner configuration match the base. The sample cannot identify the source of the extra suspension or establish a change in failure rate. Treat only this intermittent count mismatch as a known caveat. Track frequency during the next baseline and defer the definitive fix to the dedicated Windows process-control work. The fail-closed check, concurrency, timeouts, retries and assertions remain unchanged.

## Orphan Git process resolution

In an intermediate full run, a read-only `git -c core.quotepath=false symbolic-ref --quiet --short HEAD` remained suspended for at least 2,520.395 s (`parent_alive: false`, 1 suspended thread, 0.0 s CPU, `cwd` in test temp, `1 leaky`), and an earlier full run had required similar cleanup. Four Sky file-watcher tests overlapped creation time; only `open_project_cleans_orphaned_staging_temps_and_watcher_ignores_them_in_git_repo` called `open_project`.

Root cause: `open_project` starts `sky-head-watcher`, `sky-human-edit-watcher` and a detached `sky-open-rebuild-*` thread inside a process-global `SkyApp` registry. `GIT_TRACE2_EVENT` traces on the pre-fix binary showed post-exit orphaned `git.exe` processes (`ancestry: ["git.exe"]`, `No such file or directory`) in 3/3 rounds. Both watcher loops retained `Arc<SkyApp>` across `Condvar::wait_timeout` (up to 5 s), `HeadWatcherRuntime::shutdown` lacked a self-join guard, `sky-open-rebuild-*` handles were discarded and invoked `current_checkout_identity` even as temp checkouts disappeared, and Git `open_project` tests exited without tearing down `SkyApp`. When `ExitProcess` killed background threads between `CreateProcess(CREATE_SUSPENDED)` and `AssignProcessToJobObject`, the suspended child escaped Job cleanup and held nextest open.

Fix and verification (preserving `process_tree.rs` untouched): added `SkyApp::shutdown` and `shutdown_sky_app` to set a shutdown flag, stop and join both watcher workers (which no longer retain `Arc<SkyApp>` across waits and guard self-join), track and join `sky-open-rebuild-*` handles, skip post-shutdown/missing-directory Git fallbacks, invoke `sky.shutdown()` from `AppCore::shutdown` and `restart_sky_app`, and tear down `SkyApp` before `TempDir` removal in Git `open_project` tests. Added deterministic regression and boundary tests (`shutdown_drains_opened_git_project_watchers_and_open_rebuild_before_returning`, which failed before the fix, and `shutdown_is_idempotent_and_blocks_post_shutdown_watchers_and_open_rebuild`). After the fix, 17/17 targeted strict tests passed in 28.691 s, 6/6 `GIT_TRACE2_EVENT` rounds recorded 0 orphaned ancestries, 0 missing-directory errors and 0 surviving children, and the final unassisted full suite finished cleanly with 0 leaks.

## Rollback

For rollback, restore the affected paths as a unit from the base, including manifests, lockfile, workflow, tests and documentation. Recover historical outputs from that tree or extract the archive into a separate directory and verify it first. Recheck feature isolation, the offline rehearsal, quota behavior, application smoke, visual scenarios and the full suite. No data migration is required.
