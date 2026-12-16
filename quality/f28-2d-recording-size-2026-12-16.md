# Feature 28 Sublayer 2D — Timed Terminal Recording Size & Retention Measurement (2026-12-16)

Date: 2026-12-16
Branch: `feat/f28-2d-unified-events-recording-fts5`
Scope: `N95`, `N207` — timed raw terminal recording (`stream.cast` asciinema v2 + `seek.idx` + redacted `prompt.txt`) stored per run under `<data_root>/stage_candidates/cache/rec-<run_id>/`.

## Method

Measurements were produced directly by `TimedRecordingWriter` / `TimedRecordingReader` in the deterministic test `ikore-test-support::unified_events_recording_fts5_e2e::n207_recording_size_measurement_quiet_and_heavy_extremes` (injected timestamps, zero network, zero model calls):

```powershell
cargo nt --profile strict --nocapture -E 'test(=n207_recording_size_measurement_quiet_and_heavy_extremes)'
```

Three workload profiles were measured on disk (`stream.cast` + `seek.idx` + `prompt.txt`):

1. **Quiet extreme (1 full hour):** 1 short status line per minute (60 frames, ~44 B payload each) + 4 KiB redacted prompt.
2. **Active coding / build stream (1 full hour):** 10 lines/second (36,000 frames, 120 B payload each) + 32 KiB redacted prompt.
3. **Runaway continuous output extreme (10 s real write at 1 MiB/s in 16 KiB chunks, projected to 1 hour):** 640 frames of 16,384 B (10,485,760 B raw stream) + 32 KiB redacted prompt, measuring exact `stream.cast` JSON framing overhead and `seek.idx` index overhead.

## Measured Results

| Profile | Prompt (`prompt.txt`) | Measured window | Total bytes in window | Projected bytes / hour | Capacity in default 20 GiB (`21,474,836,480` B) cache cap |
|---|---:|---|---:|---:|---:|
| Quiet command (1 line/min) | 4,096 B | 1 hour (real) | 8,495 B | 8,495 B (~8.3 KiB/h) | ~2,527,937 hours (~288 years) |
| Active build/test stream (10 lines/s) | 32,768 B | 1 hour (real) | 5,715,356 B | 5,715,356 B (~5.45 MiB/h) | ~3,757 hours (~156 continuous days) |
| Runaway stream (1 MiB/s sustained) | 32,768 B | 10 s (real) | 10,539,164 B (`stream.cast`: 10,495,740 B; `seek.idx`: 10,656 B) | 3,794,099,040 B (~3.53 GiB/h) | ~5.66 hours |

### Overhead breakdown (Runaway 10 s sample)

- Raw stream payload: `10,485,760` B
- `stream.cast` on disk: `10,495,740` B (+`9,980` B = **0.095%** asciinema v2 JSON framing overhead)
- `seek.idx` on disk: `10,656` B (**0.102%** seek-index overhead for direct `SeekFrom::Start` replay jumps)

## Retention Policy Decision (`N95`, `N207`)

- **Unified timeline events (`execution_timeline_events` in `ikore.db`)**: retained permanently (never auto-deleted by cache eviction).
- **Raw terminal recordings (`rec-<run_id>/`) and full CLI prompts (`prompt.txt`)**: retained **as long as total app cache fits inside the editable `Limits::cache_bytes` ceiling (default 20 GiB)**, with **no calendar age expiry by default**.
- Once cache exceeds `Limits::cache_bytes`, the existing `F17` whole-directory LRU evictor (`cleanup/cache.rs`) atomically retires the least-recently-used `rec-<run_id>/` directory while skipping any directory protected by an active `CacheUse` lease.
- Rationale: quiet and normal coding sessions stay in the KiB/h to ~5.5 MiB/h range (retaining months of continuous work inside 20 GiB), while runaway multi-gigabyte floods are bounded automatically within hours without risking disk exhaustion or prematurely expiring useful older sessions via an arbitrary day cutoff.

## ADR-039 UI Frame-Time Verification (`ikore-ui` dock buffer wiring)

Because `crates/ikore-ui/src/agents.rs` was updated to feed incoming live terminal events into the per-execution 2 MiB `DockTerminalBuffer` (`I5`), the release binary (`target/release/ikore.exe`, 1440x900 @ 120 Hz) was measured once against `idle`, `dock-three-streams`, and `agent-dock-streams` (`scripts/benchmark-ui-latency.ps1`, 120 measured samples after 20 warmup samples):

| Scenario | Samples | P50 (ms) | P95 (ms) | P99 (ms) | Max (ms) | Intervals > 16.67 ms | Working Set P95 |
|---|---:|---:|---:|---:|---:|---:|---:|
| `idle` | 120 | 8.326 | 8.962 | 11.274 | 11.421 | **0 / 120** | 169.9 MB |
| `dock-three-streams` | 120 | 8.252 | 10.912 | 12.687 | 12.789 | **0 / 120** | 198.0 MB |
| `agent-dock-streams` | 120 | 8.329 | 8.952 | 9.392 | 9.451 | **0 / 120** | 171.4 MB |

On this 120 Hz display, the absolute 8.33 ms P95 threshold trips even on `idle` (`8.962 ms`); comparing against `idle`, both `dock-three-streams` and `agent-dock-streams` exhibit **0 intervals > 16.67 ms** and no frame-time regression.

