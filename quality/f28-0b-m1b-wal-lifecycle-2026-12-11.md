# F28 0B · M1b WAL lifecycle, checkpoint, open-per-call breakdown & connection reuse (2026-12-11)

Covers N152 and N102 (post-review additions C2, D4, D5; complements M1 without replacing it). Raw data: `f28-0b-m1b-wal-lifecycle-2026-12-11.json`. Every number in this file is read from that JSON by `f28_bench` (`--render-only` regenerates it). Migrated schema objects in `sqlite_master`: **558**.

## Criterion output

every WAL lifecycle variant must record log_frames > 0 during the final RESTART phase (enforced by ensure_checkpoint_measured).

## Proposed defaults & measured observations (for `1A`)

Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written in the report; `design choice` = project decision with no series behind it.

- `checkpoint_sequence_ms__wal_sync_full` = **7.77** [measured]: median `RESTART` (2.04 ms) + `TRUNCATE` (5.73 ms) elapsed time for `wal_sync_full` with sentinel open (10996.00 WAL frames); differences between unlimited and `_limit64` variants reflect round-to-round noise
- `checkpoint_sequence_ms__wal_sync_full_limit64` = **7.18** [measured]: median `RESTART` (1.62 ms) + `TRUNCATE` (5.84 ms) elapsed time for `wal_sync_full_limit64` with sentinel open (11967.00 WAL frames); differences between unlimited and `_limit64` variants reflect round-to-round noise
- `checkpoint_sequence_ms__wal_sync_normal` = **21.51** [measured]: median `RESTART` (0.05 ms) + `TRUNCATE` (21.47 ms) elapsed time for `wal_sync_normal` with sentinel open (39399.00 WAL frames); differences between unlimited and `_limit64` variants reflect round-to-round noise
- `checkpoint_sequence_ms__wal_sync_normal_limit64` = **22.89** [measured]: median `RESTART` (0.05 ms) + `TRUNCATE` (22.85 ms) elapsed time for `wal_sync_normal_limit64` with sentinel open (39705.00 WAL frames); differences between unlimited and `_limit64` variants reflect round-to-round noise
- `journal_size_limit_mib` = **64** [design choice]: `journal_size_limit` caps only the file size retained AFTER a checkpoint (measured post-checkpoint = 0.00 MiB), NOT the peak during sustained load (measured peak under closed-loop NORMAL+limit64 = 156.01 MiB, which EXCEEDS 64 MiB); applied on every connection open
- `periodic_passive_checkpoint_observation` = **none: peak 156.0 MiB | 1s: peak 149.6 MiB, write p99 20.54 ms | 5s: peak 147.6 MiB, write p99 20.47 ms** [measured]: 1 s and 5 s are test parameters, not decreed product values; compare peak WAL reduction vs. write p99 before adding a background checkpointer in 1A
- `paced_50ms_open_per_call_write_p99_ms` = **rollback 1765.86 ms | FULL 1832.94 ms | NORMAL 327.22 ms (read p99: rollback 388.19, FULL 295.12, NORMAL 321.47)** [measured]: p99 latency with 15 open-per-call connections and a 50 ms mean think time (dominated by intra-process open contention at 15 threads; see phase breakdown and F28-Q5)
- `paced_50ms_reused_conn_write_p99_ms` = **rollback 218.06 ms | FULL 55.67 ms | NORMAL 9.02 ms (read p99: rollback 238.61, FULL 11.65, NORMAL 0.88)** [measured]: p99 latency with one reused connection per thread and a 50 ms mean think time (compares journal modes without open-per-call overhead; see F28-Q5)
- `open_per_call_phase_breakdown_wal_normal_read_only` = **1t p50 total 4.78 ms (open 3.39 + first_stmt 0.02 + op 0.34 + close 0.86) | 15t p50 total 294.93 ms (open 211.26 + first_stmt 0.05 + op 2.20 + close 78.01)** [measured]: open-per-call phase split on migrated schema (558 objects in `sqlite_master`); intra-process contention under 15 threads is observed directly (schema reload / allocator contention is a hypothesis, not profiled by call stack); motivates F28-Q5
- `pragmas_on_every_connection_open` = **foreign_keys=ON; busy_timeout=5000; journal_size_limit=67108864 (+ synchronous=NORMAL if NORMAL chosen)** [design choice]: in SQLite only `journal_mode=WAL` persists in the database header; `synchronous` and `journal_size_limit` are per-connection and must run whenever a connection is opened

**Implementation note for `1A`:** Only `PRAGMA journal_mode=WAL` persists in the database header. `PRAGMA synchronous` and `PRAGMA journal_size_limit` are per-connection and MUST be executed whenever a connection is opened (whether open-per-call or pooled; see `F28-Q5`).

## 1. Final WAL checkpoint and periodic `PASSIVE` variants (15_3w12r, median of 3 rounds)

The open sentinel keeps the WAL available after the workers close. `RESTART` performs the checkpoint and reports the frame counts. `TRUNCATE` then shrinks the WAL file. The total column measures both calls together. Each timing column shows its own median. Differences in checkpoint duration between unlimited (`wal_sync_*`) and `*_limit64` rows are round-to-round variance/noise, not a speedup from `journal_size_limit`.

| variant | write p50 | write p99 | writes/s | WAL peak MiB | WAL pre-cp MiB | log_frames | checkpointed | RESTART ms | TRUNCATE ms | Total ms | WAL post-cp MiB |
|---|---|---|---|---|---|---|---|---|---|---|---|
| wal_sync_full | 1.63 | 136.42 | 363.86 | 43.20 | 43.20 | 10996.00 | 10996.00 | 2.04 | 5.73 | 7.77 | 0.00 |
| wal_sync_normal | 0.45 | 20.56 | 1354.40 | 154.80 | 154.80 | 39399.00 | 39399.00 | 0.05 | 21.47 | 21.51 | 0.00 |
| wal_sync_full_limit64 | 1.68 | 86.10 | 365.03 | 47.02 | 47.02 | 11967.00 | 11967.00 | 1.62 | 5.84 | 7.18 | 0.00 |
| wal_sync_normal_limit64 | 0.44 | 25.35 | 1324.68 | 156.01 | 156.01 | 39705.00 | 39705.00 | 0.05 | 22.85 | 22.89 | 0.00 |
| wal_sync_normal_limit64_passive_1s | 0.43 | 20.54 | 1315.49 | 149.65 | 149.65 | 38087.00 | 38087.00 | 0.04 | 14.28 | 14.32 | 0.00 |
| wal_sync_normal_limit64_passive_5s | 0.43 | 20.47 | 1272.59 | 147.59 | 147.59 | 37562.00 | 37562.00 | 11.17 | 16.08 | 27.42 | 0.00 |

**Note:** Under sustained closed-loop load, peak `-wal` size **exceeded** `journal_size_limit` (64 MiB). `PRAGMA journal_size_limit` only caps the file size retained *after* a checkpoint completes, not peak growth while active readers hold snapshots. Compare the `passive_1s` and `passive_5s` rows above to see how periodic `PASSIVE` checkpoints trade peak WAL size against write p99.

## 2. Open-per-call phase breakdown (D4: `sqlite_master` = 558 objects, median of 3 rounds, ms)

Each iteration times four consecutive steps on a fresh connection: `open+pragmas` (`Connection::open` + `busy_handler` + `foreign_keys=ON` + `synchronous`), `first_stmt` (`SELECT 1 FROM f28_bench_events LIMIT 0`, forcing SQLite to load and parse `sqlite_master` and attach WAL/SHM if not already triggered by a pragma), `operation` (`read_once` or `write_once`), and `close` (`drop(conn)`). Note: in `wal_sync_normal`, `PRAGMA synchronous=NORMAL` triggers schema load inside `open+pragmas`, so that cost appears in `open` rather than `1st stmt`; in `rollback` and `wal_sync_full`, schema load occurs in `1st stmt`. **Hypothesis:** intra-process contention under 15 threads is consistent with parallel schema parsing / internal SQLite allocator or mutex contention inside a single process, though no CPU stack profiler was run to prove the internal SQLite lock.

| mix | mode | open p50 | open p99 | 1st stmt p50 | 1st stmt p99 | op p50 | op p99 | close p50 | close p99 | total p50 | total p99 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 1_0w1r_read_only | rollback_delete_sync_full | 0.19 | 0.84 | 2.57 | 4.36 | 0.36 | 1.02 | 0.35 | 1.13 | 3.60 | 6.02 |
| 1_0w1r_read_only | wal_sync_full | 0.19 | 0.73 | 3.24 | 5.51 | 0.34 | 0.78 | 0.89 | 2.35 | 4.91 | 8.79 |
| 1_0w1r_read_only | wal_sync_normal | 3.39 | 5.77 | 0.02 | 0.07 | 0.34 | 0.80 | 0.86 | 2.29 | 4.78 | 7.98 |
| 1_1w0r_write_only | rollback_delete_sync_full | 0.52 | 1.56 | 2.65 | 3.96 | 4.36 | 6.50 | 0.47 | 1.09 | 8.29 | 12.46 |
| 1_1w0r_write_only | wal_sync_full | 0.52 | 1.67 | 3.24 | 5.08 | 3.18 | 10.76 | 2.83 | 5.19 | 10.09 | 18.13 |
| 1_1w0r_write_only | wal_sync_normal | 3.78 | 6.09 | 0.02 | 0.06 | 2.19 | 3.23 | 3.37 | 11.45 | 9.58 | 18.24 |
| 15_0w15r_read_only | rollback_delete_sync_full | 1.80 | 51.92 | 206.38 | 270.30 | 2.37 | 24.75 | 78.11 | 115.57 | 293.15 | 367.14 |
| 15_0w15r_read_only | wal_sync_full | 1.78 | 36.29 | 208.50 | 287.59 | 2.24 | 20.41 | 77.39 | 125.05 | 294.27 | 373.16 |
| 15_0w15r_read_only | wal_sync_normal | 211.26 | 337.17 | 0.05 | 0.16 | 2.20 | 26.38 | 78.01 | 129.97 | 294.93 | 423.79 |
| 15_3w12r_read_heavy | rollback_delete_sync_full | 1.32 | 5.34 | 245.51 | 460.32 | 3.70 | 534.17 | 61.59 | 79.71 | 324.26 | 1229.09 |
| 15_3w12r_read_heavy | wal_sync_full | 1.72 | 36.99 | 215.24 | 299.90 | 2.02 | 26.29 | 76.87 | 131.96 | 298.40 | 406.98 |
| 15_3w12r_read_heavy | wal_sync_normal | 211.90 | 287.27 | 0.42 | 2.25 | 1.90 | 26.33 | 76.61 | 113.79 | 293.01 | 378.21 |

## 3. 15-worker closed-loop comparison: open-per-call vs. one reused connection per thread (median of 3 rounds, ms)

### 3a. Production open-per-call pattern (open -> pragmas -> 1 op -> close)

| mix | mode | write p50 | write p95 | write p99 | read p50 | read p95 | read p99 | lock wait p99 | busy>5s | WAL peak MiB |
|---|---|---|---|---|---|---|---|---|---|---|
| 15_3w12r_read_heavy | rollback_delete_sync_full | 123.66 | 1991.36 | 3301.02 | 285.28 | 363.75 | 380.71 | 1313.61 | 0 | 0.00 |
| 15_3w12r_read_heavy | wal_sync_full | 446.22 | 1856.52 | 2044.86 | 263.11 | 299.04 | 352.30 | 877.42 | 0 | 0.66 |
| 15_3w12r_read_heavy | wal_sync_normal | 290.66 | 346.88 | 370.50 | 293.82 | 338.64 | 366.23 | 0.00 | 0 | 1.37 |
| 15_8w7r_write_heavy | rollback_delete_sync_full | 185.61 | 4022.39 | 5161.33 | 207.57 | 254.17 | 256.66 | 3982.62 | 0 | 0.00 |
| 15_8w7r_write_heavy | wal_sync_full | 339.36 | 3980.11 | 4178.85 | 195.72 | 207.56 | 215.29 | 3143.69 | 4 | 0.94 |
| 15_8w7r_write_heavy | wal_sync_normal | 291.27 | 346.84 | 390.79 | 297.49 | 365.33 | 385.22 | 9.30 | 0 | 3.28 |

### 3b. One reused connection per thread (isolates journal modes without open-per-call overhead)

| mix | mode | write p50 | write p95 | write p99 | read p50 | read p95 | read p99 | lock wait p99 | busy>5s | WAL peak MiB |
|---|---|---|---|---|---|---|---|---|---|---|
| 15_3w12r_read_heavy | rollback_delete_sync_full | 4.60 | 9.28 | 411.19 | 32.14 | 294.27 | 2421.57 | 1536.33 | 0 | 0.00 |
| 15_3w12r_read_heavy | wal_sync_full | 1.64 | 4.17 | 139.75 | 2.79 | 8.73 | 19.42 | 0.00 | 0 | 43.19 |
| 15_3w12r_read_heavy | wal_sync_normal | 0.43 | 5.17 | 20.73 | 2.84 | 13.65 | 23.16 | 3.67 | 0 | 159.70 |
| 15_8w7r_write_heavy | rollback_delete_sync_full | 4.62 | 9.38 | 5116.28 | 38.09 | 242.26 | 2533.28 | 1839.97 | 0 | 0.00 |
| 15_8w7r_write_heavy | wal_sync_full | 2.43 | 73.25 | 538.25 | 2.22 | 3.22 | 5.32 | 19.58 | 0 | 45.07 |
| 15_8w7r_write_heavy | wal_sync_normal | 0.52 | 9.73 | 85.12 | 2.37 | 4.48 | 8.88 | 19.56 | 0 | 158.92 |

## 4. Realistic paced workload (15 connections, 3w/12r, mean 50.0 ms exponential think time, median of 3 rounds, ms)

Compares production open-per-call against one reused connection per thread across all three journal modes (`F28-Q1`, `F28-Q5`):

| pattern | mode | write p50 | write p95 | write p99 | read p50 | read p95 | read p99 | lock wait p99 | busy>5s | writes/s | WAL peak MiB |
|---|---|---|---|---|---|---|---|---|---|---|---|
| open_per_call | rollback_delete_sync_full | 345.31 | 1558.39 | 1765.86 | 242.11 | 342.23 | 388.19 | 827.25 | 0 | 5.19 | 0.00 |
| open_per_call | wal_sync_full | 361.11 | 1725.01 | 1832.94 | 239.11 | 278.00 | 295.12 | 947.98 | 0 | 5.61 | 0.73 |
| open_per_call | wal_sync_normal | 258.01 | 291.76 | 327.22 | 260.71 | 296.61 | 321.47 | 0.00 | 0 | 9.47 | 1.27 |
| reused_per_thread | rollback_delete_sync_full | 4.74 | 36.57 | 218.06 | 0.50 | 22.00 | 238.61 | 54.66 | 0 | 45.62 | 0.00 |
| reused_per_thread | wal_sync_full | 1.20 | 3.47 | 55.67 | 0.34 | 0.71 | 11.65 | 1.40 | 0 | 56.31 | 3.96 |
| reused_per_thread | wal_sync_normal | 0.18 | 0.47 | 9.02 | 0.34 | 0.67 | 0.88 | 0.00 | 0 | 59.23 | 4.06 |

## Limits of the measurement

- `passive_1s` and `passive_5s` intervals are test parameters chosen to probe the trade-off, not decreed product values.
- Synthetic 64 MiB migrated schema (558 `sqlite_master` objects); Nathan's real `ikore.db` was never read or copied.
- The open-per-call breakdown isolates phases by wall clock; the exact internal SQLite mutex causing intra-process contention is stated as a hypothesis.
