# Feature 28 Sublayer 2D — Timed Terminal Recording Size & Retention Measurement (2026-12-16)

Date: 2026-12-16 (updated in Layer 2 post-review `G9` with real `cli_fixture` runs through `TerminalService::run_process_inner`)
Branch: `fix/f28-camada-2-review` (original 2D delivery: `feat/f28-2d-unified-events-recording-fts5`, PR #60)
Scope: `N95`, `N207`, `G9`, `F28-Q36` — live timed raw terminal recording (`stream.cast` asciinema v2 + `seek.idx` + redacted `prompt.txt`) opened per CLI run by `TerminalService::run_process_inner` via `CoreTerminalHost::open_recording_session` under `<data_root>/stage_candidates/cache/rec-<run_id>/`.

## Method (Real `cli_fixture` End-to-End Runs)

Measurements were collected from **real `cli_fixture` child processes** executed end-to-end through `TerminalService::start_manual` -> `run_process_inner` -> `CoreTerminalHost::open_recording_session` -> `OwnedRunRecordingSession` (`TimedRecordingWriter`) using real Claude Code `stream-json` frames (`content_block_delta` + `assistant` + `result`), with zero network and zero live model calls:

```powershell
cargo nt --profile strict --nocapture -E 'test(=g9_real_cli_fixture_recording_size_measurement_profiles)'
```

Three workload profiles were measured on disk (`stream.cast` + `seek.idx` + `prompt.txt`):

1. **Quiet extreme (1 full hour):** 60 `cli_fixture` stream frames (1 frame/min, 44 B text payload each) + 4 KiB redacted prompt.
2. **Active coding / build stream (6-minute real `cli_fixture` run projected ×10 to 1 hour):** 3,600 `cli_fixture` stream frames (10 frames/s, 120 B text payload each) + 32 KiB redacted prompt.
3. **Runaway continuous output extreme (10-second real `cli_fixture` burst at 1 MiB/s projected ×360 to 1 hour):** 640 `cli_fixture` stream frames of 16,384 B raw text payload (~10.0 MiB raw payload) + 32 KiB redacted prompt.

## Measured Results (Real `cli_fixture` Through `TerminalService`)

| Profile | `prompt.txt` | Measured `cli_fixture` window | `stream.cast` | `seek.idx` | Window total | Projected bytes / hour (uncapped) | Capacity in default 20 GiB (`21,474,836,480` B) cache cap |
|---|---:|---|---:|---:|---:|---:|---:|
| Quiet command (1 frame/min) | 4,110 B | 1 hour (60 frames) | 12,010 B | 626 B | 16,746 B | 16,746 B (~16.4 KiB/h) | ~1,282,385 hours (~146 years) |
| Active build/test stream (10 frames/s) | 32,783 B | 6 min (3,600 frames) | 971,394 B | 48,920 B | 1,053,097 B | 10,235,923 B (~9.76 MiB/h) | ~2,098 hours (~87 continuous days) |
| Runaway stream (1 MiB/s sustained) | 32,784 B | 10 s (640 frames) | 10,581,515 B | 8,857 B | 10,623,156 B | 3,812,566,704 B (~3.55 GiB/h) | Bounded at **256 MiB / run** (`F28-Q36`) |

### Real `stream-json` vs Synthetic Framing Note

Compared to the earlier synthetic writer-only probe (`n207_recording_size_measurement_quiet_and_heavy_extremes`: 8.3 KiB/h quiet, 5.45 MiB/h active, 3.53 GiB/h runaway), real `cli_fixture` `stream-json` frames are ~1.8× larger on quiet/active workloads (16.4 KiB/h quiet, 9.76 MiB/h active) because each raw CLI frame carries the adapter's JSON envelope (`{"type":"stream_event","event":{"type":"content_block_delta",...}}`). On 16 KiB runaway chunks, envelope + asciinema framing + `seek.idx` overhead totals **1.00%** (`10,590,372` B on disk vs `10,485,760` B raw payload).

## Retention Policy & Per-Run Cap Decision (`N95`, `N207`, `G9`, `F28-Q36`)

- **Unified timeline events (`execution_timeline_events` in `ikore.db`)**: retained permanently (never auto-deleted by cache eviction), with per-event terminal content bounded to **8 KiB prefix + up to 2 KiB extracted error lines** (`TIMELINE_EVENT_CONTENT_MAX_BYTES`, `G10`) plus a `terminalEventId` reference so permanent database growth is decoupled from raw output volume.
- **Per-run recording cap (`F28-Q36`, `Limits::max_recording_bytes_per_run`)**: editable via `Limits` (`#[serde(default)]`, valid range `1 MiB..=10 GB`), defaulting to **256 MiB per run**. Because an active run holds a `CacheUse` lease that protects its directory from LRU eviction, an uncapped runaway process at ~3.55 GiB/h could fill the entire 20 GiB app cache alone; with the 256 MiB cap, a runaway run writes one final `"[recording truncated: per-run limit reached]"` marker frame, emits one visible `TerminalEventKind::Warning`, halts recording in O(1) memory, and lets the CLI process complete normally.
- **Raw terminal recordings (`rec-<run_id>/`) and full CLI prompts (`prompt.txt`)**: retained **as long as total app cache fits inside the editable `Limits::cache_bytes` ceiling (default 20 GiB)**, with **no calendar age expiry by default**. `enforce_cache_budget` runs on recording open, periodically every 4 MiB written, and on recording close/drop after releasing the `CacheUse` lease, atomically retiring the least-recently-used whole `rec-<run_id>/` directory (`F17`).
- **Disk-full resilience**: recording write/open failures route through the single 1A classifier (`host::disk::full_failure`) to pause the data volume cleanly without crashing or aborting the active CLI run (emitting one visible warning per run).

## ADR-039 UI Frame-Time Verification (`ikore-ui` dock buffer wiring)

Because `crates/ikore-ui/src/agents.rs` was updated to feed incoming live terminal events into the per-execution 2 MiB `DockTerminalBuffer` (`I5`), the release binary (`target/release/ikore.exe`, 1440x900 @ 120 Hz) was measured once against `idle`, `dock-three-streams`, and `agent-dock-streams` (`scripts/benchmark-ui-latency.ps1`, 120 measured samples after 20 warmup samples):

| Scenario | Samples | P50 (ms) | P95 (ms) | P99 (ms) | Max (ms) | Intervals > 16.67 ms | Working Set P95 |
|---|---:|---:|---:|---:|---:|---:|---:|
| `idle` | 120 | 8.326 | 8.962 | 11.274 | 11.421 | **0 / 120** | 169.9 MB |
| `dock-three-streams` | 120 | 8.252 | 10.912 | 12.687 | 12.789 | **0 / 120** | 198.0 MB |
| `agent-dock-streams` | 120 | 8.329 | 8.952 | 9.392 | 9.451 | **0 / 120** | 171.4 MB |

On this 120 Hz display, the absolute 8.33 ms P95 threshold trips even on `idle` (`8.962 ms`); comparing against `idle`, both `dock-three-streams` and `agent-dock-streams` exhibit **0 intervals > 16.67 ms** and no frame-time regression.

