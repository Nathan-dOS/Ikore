# F28 0B · M1b WAL lifecycle, real checkpoint, open-per-call & realistic pace (2026-12-11)

Covers N152 and N102 (post-review addition C2; complements M1 without replacing it). Raw data: `f28-0b-m1b-wal-lifecycle-2026-12-11.json`. Every number in this file is read from that JSON by `f28_bench` (`--render-only` regenerates it).

## Criterion output

every WAL lifecycle variant must record log_frames > 0 during the final RESTART phase (enforced by ensure_checkpoint_measured).

## Proposed defaults & measured observations (for `1A`)

Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written in the report; `design choice` = project decision with no series behind it.

- `checkpoint_sequence_ms__wal_sync_full` = **12.647** [measured]: median elapsed time for `RESTART` followed by `TRUNCATE` with the sentinel open (12152.00 WAL frames reported by `RESTART`)
- `checkpoint_sequence_ms__wal_sync_normal` = **53.6726** [measured]: median elapsed time for `RESTART` followed by `TRUNCATE` with the sentinel open (28628.00 WAL frames reported by `RESTART`)
- `journal_size_limit_mib` = **64** [design choice]: `journal_size_limit` caps only the file size retained AFTER a checkpoint (measured post-checkpoint = 0.00 MiB), NOT the peak during sustained load (measured peak under closed-loop NORMAL+limit64 = 112.48 MiB, which EXCEEDS 64 MiB); applied on every connection open
- `periodic_passive_checkpoint_observation` = **none: peak 112.5 MiB | 1s: peak 98.0 MiB, write p99 36.07 ms | 5s: peak 112.2 MiB, write p99 35.70 ms** [measured]: 1 s and 5 s are test parameters, not decreed product values; compare peak WAL reduction vs. write p99 before adding a background checkpointer in 1A
- `paced_50ms_write_p99_ms__full_vs_normal` = **rollback 1604.53 ms | FULL 1073.78 ms | NORMAL 203.83 ms (read p99: rollback 222.14, FULL 206.95, NORMAL 189.94)** [measured]: p99 latency with 15 open-per-call connections and a 50 ms mean think time
- `pragmas_on_every_connection_open` = **foreign_keys=ON; busy_timeout=5000; journal_size_limit=67108864 (+ synchronous=NORMAL if NORMAL chosen)** [design choice]: in SQLite only `journal_mode=WAL` persists in the database header; `synchronous` and `journal_size_limit` are per-connection and must run inside `PersistenceService::connection` on every open

**Implementation note for `1A`:** Only `PRAGMA journal_mode=WAL` persists in the database header. `PRAGMA synchronous` and `PRAGMA journal_size_limit` are per-connection and MUST be executed on every `PersistenceService::connection` open.

## 1. Final WAL checkpoint and periodic `PASSIVE` variants (15_3w12r, median of 3 rounds)

The open sentinel keeps the WAL available after the workers close. `RESTART` performs the checkpoint and reports the frame counts. `TRUNCATE` then shrinks the WAL file. The total column measures both calls together. Each timing column shows its own median.

| variant | write p50 | write p99 | writes/s | WAL peak MiB | WAL pre-cp MiB | log_frames | checkpointed | RESTART ms | TRUNCATE ms | Total ms | WAL post-cp MiB |
|---|---|---|---|---|---|---|---|---|---|---|---|
| wal_sync_full | 2.11 | 113.08 | 343.16 | 41.69 | 41.69 | 10611.00 | 10611.00 | 33.44 | 9.62 | 41.57 | 0.00 |
| wal_sync_normal | 0.59 | 39.43 | 1008.81 | 114.30 | 114.30 | 29090.00 | 29090.00 | 0.06 | 21.23 | 21.29 | 0.00 |
| wal_sync_full_limit64 | 1.92 | 96.77 | 392.30 | 47.75 | 47.75 | 12152.00 | 12152.00 | 4.01 | 9.05 | 12.65 | 0.00 |
| wal_sync_normal_limit64 | 0.58 | 55.35 | 989.63 | 112.48 | 112.48 | 28628.00 | 28628.00 | 32.88 | 17.52 | 53.67 | 0.00 |
| wal_sync_normal_limit64_passive_1s | 0.59 | 36.07 | 840.61 | 98.02 | 98.02 | 24946.00 | 24946.00 | 0.06 | 15.48 | 15.53 | 0.00 |
| wal_sync_normal_limit64_passive_5s | 0.59 | 35.70 | 986.50 | 112.20 | 112.20 | 28555.00 | 28555.00 | 5.10 | 18.99 | 24.09 | 0.00 |

**Note:** Under sustained closed-loop load, peak `-wal` size **exceeded** `journal_size_limit` (64 MiB). `PRAGMA journal_size_limit` only caps the file size retained *after* a checkpoint completes, not peak growth while active readers hold snapshots. Compare the `passive_1s` and `passive_5s` rows above to see how periodic `PASSIVE` checkpoints trade peak WAL size against write p99.

## 2. Production open-per-call pattern (open → pragmas → 1 op → close, 15 workers, median of 3 rounds, ms)

| mix | mode | write p50 | write p95 | write p99 | read p50 | read p95 | read p99 | lock wait p99 | busy>5s | WAL peak MiB |
|---|---|---|---|---|---|---|---|---|---|---|
| 15_3w12r_read_heavy | rollback_delete_sync_full | 131.94 | 2522.65 | 4649.39 | 160.68 | 332.17 | 455.99 | 203.44 | 0 | 0.00 |
| 15_3w12r_read_heavy | wal_sync_full | 251.11 | 1324.76 | 2054.59 | 144.42 | 234.40 | 276.31 | 693.54 | 0 | 1.09 |
| 15_3w12r_read_heavy | wal_sync_normal | 156.19 | 247.75 | 292.79 | 155.51 | 253.44 | 285.42 | 9.58 | 0 | 2.34 |
| 15_8w7r_write_heavy | rollback_delete_sync_full | 103.05 | 2793.17 | 5094.40 | 104.60 | 184.03 | 229.46 | 3173.99 | 0 | 0.00 |
| 15_8w7r_write_heavy | wal_sync_full | 161.70 | 2174.61 | 3380.56 | 78.57 | 114.64 | 134.82 | 1981.14 | 0 | 2.09 |
| 15_8w7r_write_heavy | wal_sync_normal | 157.09 | 309.90 | 422.67 | 160.36 | 293.63 | 413.94 | 35.12 | 0 | 5.87 |

## 3. Realistic paced workload (15 connections, 3w/12r, open-per-call, mean 50.0 ms exponential think time, median of 3 rounds, ms)

| mode | write p50 | write p95 | write p99 | read p50 | read p95 | read p99 | lock wait p99 | busy>5s | writes/s | WAL peak MiB |
|---|---|---|---|---|---|---|---|---|---|---|
| rollback_delete_sync_full | 213.89 | 951.72 | 1604.53 | 112.97 | 189.78 | 222.14 | 383.89 | 0 | 8.96 | 0.00 |
| wal_sync_full | 127.50 | 526.18 | 1073.78 | 87.21 | 160.29 | 206.95 | 244.39 | 0 | 12.56 | 1.69 |
| wal_sync_normal | 94.45 | 155.95 | 203.83 | 96.31 | 164.80 | 189.94 | 3.74 | 0 | 18.04 | 2.46 |

## Limits of the measurement

- `passive_1s` and `passive_5s` intervals are test parameters chosen to probe the trade-off, not decreed product values.
- Synthetic 64 MiB migrated V86 schema; Nathan's real `ikore.db` was never read or copied.
- Open-per-call isolates SQLite open/SHM-attach cost; real `PersistenceService` queries vary in SQL complexity.
