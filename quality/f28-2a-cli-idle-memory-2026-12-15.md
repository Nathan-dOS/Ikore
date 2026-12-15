# F28 2A Real CLI Idle Memory Measurement (Windows, 2026-12-15)

Measures idle Job-Object memory (`WorkingSetSize` and `PrivateUsage`) for the three installed CLIs marked **Ready** in Sublayer `1B` ([CLI isolation report](f28-1b-cli-isolation-2026-12-14.md)).

## Method and safety constraints (`F28-Q2`, `N140`, `F28-Q18`)

- **Model calls and tokens:** `0` model calls, `0` tokens. Each CLI was launched with `stdin` piped and held open with **zero bytes written**.
- **Account and isolation:** primary account (`RunDirectory::new(temp, None)`, no login locator environment variable redirected), empty temporary working directory outside the repository, `N140` pipeline hardening (`RunDirectory::configure_pipeline`).
- **Measurement window:** 10 s settle period followed by 5 Job-Object tree samples spaced 1 s apart via `QueryInformationJobObject(JobObjectBasicProcessIdList)` + `K32GetProcessMemoryInfo` (`OsResourceProbe::sample_job_light`).
- **Teardown:** terminated via `ProcessTreeJob::terminate()` and verified `active_processes == 0` after exit.
- **Privacy:** no email addresses, account tokens, or credential paths were read or recorded.
- **Opt-in command:** `cargo nextest run --locked --workspace --run-ignored ignored-only --no-capture -E 'test(=f28_q2_measure_real_cli_idle_memory)'`

## Results

| CLI | Installed version | Status | Job tree processes | Working set (MiB, 5 samples) | Working set median / max (MiB) | Private bytes (MiB, 5 samples) | Private bytes median / max (MiB) | Adopted admission weight (`CliMemoryWeights`) |
|---|---|---|---|---|---|---|---|---|
| Claude Code | `2.1.325` | Measured (attempt 1) | `2` | `183.89, 183.89, 183.89, 183.67, 183.67` | `183.89 / 183.89` | `361.97, 361.97, 361.97, 361.97, 361.97` | `361.97 / 361.97` | `256 MiB` (max working set + 64 MiB bridge/turn headroom, rounded up) |
| Codex | `0.155.1` | Measured (attempt 1) | `2` | `32.12, 32.12, 32.12, 32.12, 32.12` | `32.12 / 32.12` | `12.27, 12.27, 12.27, 12.27, 12.27` | `12.27 / 12.27` | `96 MiB` (max working set + 64 MiB bridge/turn headroom, rounded up) |
| OpenCode | `1.18.32` | Measured (attempt 1) | `3` | `773.07, 956.04, 983.24, 1050.51, 1194.27` | `983.24 / 1194.27` | `1156.09, 1336.05, 1394.23, 1426.46, 1609.76` | `1394.23 / 1609.76` | `1280 MiB` (max working set + 64 MiB headroom, rounded up; still warming during 10–14 s) |
| Gemini CLI | `0.60.0` | Not checked (login unchecked in 1B) | — | — | — | — | — | `384 MiB` (M2 synthetic `heavy_384mb_duty20` fallback) |
| Antigravity | — | Not checked (login unchecked in 1B) | — | — | — | — | — | `384 MiB` (M2 synthetic `heavy_384mb_duty20` fallback) |

## Notes

- Admission checks compare predicted free physical RAM (`GlobalMemoryStatusEx.ullAvailPhys`) against the 10% safety reserve (`ram_reserve_percent = 10`). Using max idle Working Set plus 64 MiB headroom (`ikore-mcp` bridge + prompt allocation) reflects physical RAM impact directly without over-blocking lean native CLIs (Codex) while accurately protecting the host against high-footprint runtimes (OpenCode).
- OpenCode's working set was still climbing during the 10–14 s window (`773 MiB → 1194 MiB`, 3 processes including the npm wrapper and runtime), so `1280 MiB` is a conservative idle lower bound; active turns may consume more and remain guarded continuously by live `GlobalMemoryStatusEx` polling before every subsequent admission.
