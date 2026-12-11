# F28 0B · M4 bridge queues with writes (2026-12-11)

Covers N148 (queue split is already Nathan's decision; M4 calibrates limits). Raw data: `f28-0b-m4-bridge-queues-2026-12-11.json`. Every number in this file is read from that JSON by `f28_bench` (`--render-only` regenerates it).

## Criterion output (minimum qualifying `(write_limit, write_depth)` per journal, pace, and clients)

Criterion: smallest (write_limit, write_depth) in separate_queues with median write refusal <= 0.1% and 0 SQLite errors, ordered by (limit + depth, limit), per (journal_mode, pace, clients).

| journal | pace | 4 clients | 15 clients | 30 clients |
|---|---|---|---|---|
| rollback_delete_sync_full | closed_loop_2ms | [1,64] | null | null |
| rollback_delete_sync_full | paced_50ms | null | null | null |
| rollback_delete_sync_full | paced_500ms | null | null | null |
| wal_sync_normal | closed_loop_2ms | [1,64] | null | null |
| wal_sync_normal | paced_50ms | [1,16] | [1,64] | null |
| wal_sync_normal | paced_500ms | [1,4] | [1,4] | [1,16] |

## Proposed defaults (what 0B proposes to `1B`; Nathan approves)

Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written in the report; `design choice` = project decision with no series behind it.

- `search_max_in_flight_per_connection` = **4** [design choice]: keeps today's Sky per-connection search limit and immediate `sky_busy` refusal intact in its own family per N148
- `write_max_in_flight_host_wide` = **1** [design choice]: SQLite allows only one writer at a time; every qualifying cell in the WAL matrix uses `write_limit = 1`, avoiding in-SQLite write contention
- `write_queue_depth_up_to_15_clis` = **16** [design choice]: under WAL, criterion returns [1,4] at `paced_500ms`, [1,64] at `paced_50ms`, and null at `closed_loop_2ms` (6 overlapping calls/CLI); `16` gives headroom over `paced_500ms` (pick 64 if `paced_50ms` bursts must stay at 0% refusal)
- `write_queue_depth_up_to_30_clis` = **64** [design choice]: under WAL, criterion returns [1,16] at `paced_500ms`, null at `paced_50ms`, and null at `closed_loop_2ms` (6 overlapping calls/CLI); `64` gives 4x headroom over `paced_500ms` and cuts `paced_50ms` burst refusals sharply
- `write_queue_timeout_ms` = **2000** [design choice]: keeps the existing unused `IpcListenerLimits::queue_timeout_ms` value (2000 ms); measured max write wait p99 across qualifying WAL cells is 73.2 ms (overall including rollback saturation: 1257.2 ms)

## Fair separate vs. shared comparison (same per-connection immediate search refusal at limit 4)

Both topologies call the exact same search admission function (`depth = 0`, immediate refusal at `4` per connection) with overlapping client window `6`. Only writes change (sharing vs. not sharing the connection's 4-slot counter). Median of 3 rounds x 5 s:

| journal | pace | clients | write l/d | sep search p99 | shr search p99 | sep search ref% | shr search ref% | sep write p99 | shr write p99 | sep write ref% | shr write ref% |
|---|---|---|---|---|---|---|---|---|---|---|---|
| rollback_delete_sync_full | closed_loop_2ms | 4 | 1/16 | 545.00 | 63.72 | 15.29 | 50.33 | 1176.69 | - | 4.79 | 48.27 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | 1/16 | 162.64 | 159.44 | 46.08 | 47.36 | - | - | 1.62 | 47.58 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | 1/64 | 165.37 | 190.07 | 67.05 | 69.76 | - | - | 0.56 | 70.19 |
| rollback_delete_sync_full | paced_50ms | 4 | 1/16 | 14.18 | 50.08 | 4.08 | 4.15 | 24.10 | - | 0.00 | 5.30 |
| rollback_delete_sync_full | paced_50ms | 15 | 1/16 | 150.40 | 143.85 | 2.64 | 4.26 | - | - | 1.11 | 4.02 |
| rollback_delete_sync_full | paced_50ms | 30 | 1/64 | 164.93 | 154.47 | 15.34 | 17.03 | - | - | 0.08 | 16.88 |
| rollback_delete_sync_full | paced_500ms | 4 | 1/16 | 16.65 | 17.88 | 0.00 | 0.00 | 23.73 | 21.16 | 0.00 | 0.00 |
| rollback_delete_sync_full | paced_500ms | 15 | 1/16 | 34.31 | 40.33 | 0.00 | 0.00 | 27.97 | 19.80 | 0.00 | 0.00 |
| rollback_delete_sync_full | paced_500ms | 30 | 1/16 | 47.05 | 38.58 | 0.00 | 0.00 | - | - | 0.00 | 0.00 |
| wal_sync_normal | closed_loop_2ms | 4 | 1/16 | 7.49 | 6.67 | 12.88 | 31.79 | 43.84 | 49.54 | 0.16 | 33.10 |
| wal_sync_normal | closed_loop_2ms | 15 | 1/16 | 40.29 | 187.54 | 19.28 | 53.59 | 376.28 | 1303.94 | 71.62 | 92.62 |
| wal_sync_normal | closed_loop_2ms | 30 | 1/64 | 105.46 | 73.05 | 11.43 | 61.35 | 1012.91 | 698.19 | 78.82 | 87.76 |
| wal_sync_normal | paced_50ms | 4 | 1/16 | 4.20 | 4.21 | 0.00 | 0.72 | 53.34 | 50.02 | 0.00 | 0.36 |
| wal_sync_normal | paced_50ms | 15 | 1/16 | 9.20 | 9.97 | 0.06 | 0.53 | 79.08 | 79.04 | 6.38 | 6.12 |
| wal_sync_normal | paced_50ms | 30 | 1/64 | 19.87 | 15.89 | 0.08 | 2.01 | 136.21 | 190.70 | 5.78 | 7.08 |
| wal_sync_normal | paced_500ms | 4 | 1/16 | 3.40 | 14.15 | 0.00 | 0.00 | 5.07 | 9.23 | 0.00 | 0.00 |
| wal_sync_normal | paced_500ms | 15 | 1/16 | 3.33 | 5.54 | 0.00 | 0.00 | 38.68 | 29.43 | 0.00 | 0.00 |
| wal_sync_normal | paced_500ms | 30 | 1/16 | 11.20 | 4.76 | 0.00 | 0.00 | 70.40 | 95.59 | 0.00 | 0.00 |

## A. Real search listener (empty index: bridge cost only, reused unchanged)

| connections | limit | window | calls/s | sky_busy % | p50 ms | p99 ms |
|---|---|---|---|---|---|---|
| 4 | 2 | 1 | 86983.00 | 0.00 | 0.04 | 0.14 |
| 4 | 2 | 4 | 284426.50 | 91.33 | 0.33 | 1.13 |
| 4 | 2 | 8 | 291411.50 | 90.65 | 0.32 | 0.82 |
| 4 | 2 | 16 | 311136.50 | 91.64 | 0.39 | 0.98 |
| 4 | 4 | 1 | 66559.50 | 0.00 | 0.05 | 0.30 |
| 4 | 4 | 4 | 79841.50 | 0.00 | 0.13 | 1.01 |
| 4 | 4 | 8 | 306475.50 | 92.16 | 0.68 | 1.36 |
| 4 | 4 | 16 | 287846.00 | 91.28 | 0.65 | 2.15 |
| 4 | 8 | 1 | 47955.00 | 0.00 | 0.05 | 0.67 |
| 4 | 8 | 4 | 69485.00 | 0.00 | 0.14 | 1.22 |
| 4 | 8 | 8 | 69441.00 | 0.00 | 0.29 | 2.40 |
| 4 | 8 | 16 | 301396.00 | 92.67 | 1.49 | 3.22 |
| 15 | 2 | 1 | 56975.50 | 0.00 | 0.14 | 1.60 |
| 15 | 2 | 4 | 304727.50 | 92.70 | 1.38 | 2.86 |
| 15 | 2 | 8 | 301093.00 | 91.95 | 1.26 | 3.17 |
| 15 | 2 | 16 | 350692.50 | 96.35 | 2.52 | 4.52 |
| 15 | 4 | 1 | 55648.00 | 0.00 | 0.14 | 1.67 |
| 15 | 4 | 4 | 66619.00 | 0.00 | 0.67 | 3.93 |
| 15 | 4 | 8 | 286766.00 | 92.04 | 2.60 | 5.74 |
| 15 | 4 | 16 | 291804.50 | 92.47 | 2.78 | 7.04 |
| 15 | 8 | 1 | 48518.50 | 0.00 | 0.15 | 2.21 |
| 15 | 8 | 4 | 61565.00 | 0.00 | 0.71 | 4.18 |
| 15 | 8 | 8 | 68850.50 | 0.00 | 1.35 | 7.39 |
| 15 | 8 | 16 | 311583.50 | 94.42 | 6.88 | 12.01 |
| 30 | 2 | 1 | 41790.50 | 0.00 | 0.40 | 4.38 |
| 30 | 2 | 4 | 207080.00 | 89.65 | 2.71 | 10.22 |
| 30 | 2 | 8 | 235046.50 | 92.25 | 3.14 | 10.47 |
| 30 | 2 | 16 | 284995.00 | 96.70 | 6.69 | 12.84 |
| 30 | 4 | 1 | 42166.00 | 0.00 | 0.39 | 4.39 |
| 30 | 4 | 4 | 63891.00 | 0.00 | 1.40 | 8.56 |
| 30 | 4 | 8 | 223387.00 | 90.92 | 6.01 | 13.27 |
| 30 | 4 | 16 | 217846.50 | 92.29 | 7.26 | 18.37 |
| 30 | 8 | 1 | 40580.00 | 0.00 | 0.37 | 5.53 |
| 30 | 8 | 4 | 55308.00 | 0.00 | 1.63 | 10.38 |
| 30 | 8 | 8 | 69886.50 | 0.00 | 2.71 | 14.11 |
| 30 | 8 | 16 | 227593.00 | 91.35 | 12.54 | 24.17 |

## B. Full write/search queue sweep (median of 3 rounds x 5 s, ms)

| journal | pace | clients | topology | write l/d | s p50 | s p95 | s p99 | s ref% | w p50 | w p95 | w p99 | w wait p99 | w ref% |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 1/0 | 18.01 | 50.12 | 85.55 | 45.63 | 10.92 | 17.43 | 106.74 | 1.50 | 88.24 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 1/4 | 53.09 | 160.26 | 925.76 | 60.02 | 30.84 | 46.56 | 604.36 | 129.94 | 47.81 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 1/16 | 30.59 | 103.80 | 545.00 | 15.29 | 94.17 | 190.49 | 1176.69 | 1109.01 | 4.79 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 1/64 | 37.78 | 136.71 | 560.07 | 30.14 | 73.83 | 145.11 | 1263.96 | 1257.25 | 0.00 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 2/16 | 51.23 | 63.78 | 63.78 | 55.40 | 70.14 | 70.14 | 70.14 | 0.05 | 0.00 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 4/0 | 63.87 | 64.75 | 64.75 | 35.29 | - | - | - | - | 13.28 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | shared_queue | 1/16 | 56.35 | 63.72 | 63.72 | 50.33 | - | - | - | - | 48.27 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 1/0 | 250.24 | 275.56 | 310.01 | 97.36 | 283.88 | 283.88 | 283.88 | 0.03 | 55.58 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 1/4 | 146.00 | 178.09 | 186.62 | 83.49 | - | - | - | - | 26.81 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 1/16 | 151.26 | 161.70 | 162.64 | 46.08 | - | - | - | - | 1.62 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 1/64 | 151.70 | 170.38 | 172.72 | 45.87 | - | - | - | - | 0.00 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 2/16 | 149.26 | 184.80 | 185.33 | 47.15 | - | - | - | - | 0.34 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 4/0 | 155.14 | 166.75 | 167.22 | 45.11 | - | - | - | - | 38.56 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | shared_queue | 1/16 | 137.10 | 159.00 | 159.44 | 47.36 | - | - | - | - | 47.58 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 1/0 | 150.88 | 161.22 | 162.11 | 68.69 | - | - | - | - | 45.67 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 1/4 | 167.72 | 192.08 | 194.86 | 68.67 | - | - | - | - | 53.18 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 1/16 | 143.16 | 167.82 | 170.62 | 67.68 | - | - | - | - | 12.45 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 1/64 | 131.69 | 165.37 | 165.37 | 67.05 | - | - | - | - | 0.56 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 2/16 | 95.58 | 187.44 | 207.71 | 69.56 | - | - | - | - | 8.96 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 4/0 | 149.65 | 160.00 | 160.00 | 66.74 | - | - | - | - | 41.22 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | shared_queue | 1/64 | 17.50 | 173.29 | 190.07 | 69.76 | - | - | - | - | 70.19 |
| rollback_delete_sync_full | paced_50ms | 4 | separate_queues | 1/0 | 9.20 | 17.88 | 17.88 | 3.75 | 14.82 | 14.82 | 14.82 | 0.03 | 20.78 |
| rollback_delete_sync_full | paced_50ms | 4 | separate_queues | 1/4 | 4.18 | 14.04 | 14.04 | 4.44 | - | - | - | - | 0.00 |
| rollback_delete_sync_full | paced_50ms | 4 | separate_queues | 1/16 | 1.36 | 14.18 | 14.18 | 4.08 | 15.29 | 24.10 | 24.10 | 17.77 | 0.00 |
| rollback_delete_sync_full | paced_50ms | 4 | separate_queues | 1/64 | 9.09 | 38.62 | 38.62 | 3.51 | 14.62 | 21.76 | 21.76 | 14.58 | 0.00 |
| rollback_delete_sync_full | paced_50ms | 4 | shared_queue | 1/16 | 42.33 | 50.08 | 50.08 | 4.15 | - | - | - | - | 5.30 |
| rollback_delete_sync_full | paced_50ms | 15 | separate_queues | 1/0 | 87.52 | 150.91 | 156.28 | 3.00 | - | - | - | - | 25.92 |
| rollback_delete_sync_full | paced_50ms | 15 | separate_queues | 1/4 | 84.99 | 150.92 | 153.76 | 3.12 | - | - | - | - | 5.69 |
| rollback_delete_sync_full | paced_50ms | 15 | separate_queues | 1/16 | 63.56 | 140.52 | 150.40 | 2.64 | - | - | - | - | 1.11 |
| rollback_delete_sync_full | paced_50ms | 15 | separate_queues | 1/64 | 52.38 | 132.03 | 139.26 | 2.31 | - | - | - | - | 0.00 |
| rollback_delete_sync_full | paced_50ms | 15 | shared_queue | 1/16 | 70.94 | 133.71 | 143.85 | 4.26 | - | - | - | - | 4.02 |
| rollback_delete_sync_full | paced_50ms | 30 | separate_queues | 1/0 | 80.56 | 165.44 | 181.95 | 15.20 | - | - | - | - | 43.99 |
| rollback_delete_sync_full | paced_50ms | 30 | separate_queues | 1/4 | 92.03 | 145.38 | 156.42 | 15.39 | - | - | - | - | 21.76 |
| rollback_delete_sync_full | paced_50ms | 30 | separate_queues | 1/16 | 126.12 | 163.83 | 166.14 | 15.80 | - | - | - | - | 2.60 |
| rollback_delete_sync_full | paced_50ms | 30 | separate_queues | 1/64 | 85.70 | 151.30 | 164.93 | 15.34 | - | - | - | - | 0.08 |
| rollback_delete_sync_full | paced_50ms | 30 | shared_queue | 1/64 | 94.98 | 152.57 | 154.47 | 17.03 | - | - | - | - | 16.88 |
| rollback_delete_sync_full | paced_500ms | 4 | separate_queues | 1/0 | 1.13 | 3.24 | 8.49 | 0.00 | 7.67 | 14.23 | 25.46 | 0.09 | 10.17 |
| rollback_delete_sync_full | paced_500ms | 4 | separate_queues | 1/4 | 1.06 | 5.24 | 5.80 | 0.00 | 7.48 | 15.49 | 15.49 | 8.52 | 0.00 |
| rollback_delete_sync_full | paced_500ms | 4 | separate_queues | 1/16 | 1.26 | 3.27 | 16.65 | 0.00 | 8.54 | 19.75 | 23.73 | 16.83 | 0.00 |
| rollback_delete_sync_full | paced_500ms | 4 | shared_queue | 1/16 | 1.23 | 4.51 | 17.88 | 0.00 | 8.29 | 15.44 | 21.16 | 0.20 | 0.00 |
| rollback_delete_sync_full | paced_500ms | 15 | separate_queues | 1/0 | 5.44 | 12.35 | 17.30 | 0.00 | 6.95 | 13.35 | 13.35 | 0.03 | 18.73 |
| rollback_delete_sync_full | paced_500ms | 15 | separate_queues | 1/4 | 1.98 | 15.56 | 15.56 | 0.00 | 14.17 | 16.57 | 16.57 | 6.81 | 0.00 |
| rollback_delete_sync_full | paced_500ms | 15 | separate_queues | 1/16 | 2.35 | 17.35 | 34.31 | 0.00 | 11.66 | 26.99 | 27.97 | 20.81 | 0.00 |
| rollback_delete_sync_full | paced_500ms | 15 | shared_queue | 1/16 | 32.39 | 40.33 | 40.33 | 0.00 | 8.83 | 19.80 | 19.80 | 13.45 | 0.00 |
| rollback_delete_sync_full | paced_500ms | 30 | separate_queues | 1/0 | 7.52 | 71.20 | 71.20 | 0.00 | - | - | - | - | 22.53 |
| rollback_delete_sync_full | paced_500ms | 30 | separate_queues | 1/4 | 11.84 | 21.79 | 21.79 | 0.00 | 24.00 | 29.90 | 29.90 | 23.98 | 0.61 |
| rollback_delete_sync_full | paced_500ms | 30 | separate_queues | 1/16 | 5.23 | 47.05 | 47.05 | 0.00 | - | - | - | - | 0.00 |
| rollback_delete_sync_full | paced_500ms | 30 | shared_queue | 1/16 | 7.47 | 38.58 | 38.58 | 0.00 | - | - | - | - | 0.00 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 1/0 | 3.84 | 6.86 | 10.26 | 15.05 | 2.04 | 4.03 | 7.99 | 1.37 | 79.07 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 1/4 | 3.71 | 6.39 | 7.54 | 13.47 | 1.02 | 4.54 | 33.52 | 26.72 | 22.99 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 1/16 | 3.71 | 6.45 | 7.49 | 12.88 | 1.43 | 24.61 | 43.84 | 42.75 | 0.16 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 1/64 | 3.71 | 6.49 | 7.85 | 12.94 | 1.54 | 27.36 | 50.46 | 47.95 | 0.00 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 2/16 | 3.32 | 5.37 | 6.38 | 14.04 | 1.55 | 4.51 | 6.95 | 3.94 | 0.00 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 4/0 | 3.82 | 6.56 | 7.91 | 14.33 | 1.98 | 4.59 | 6.68 | 1.35 | 0.77 |
| wal_sync_normal | closed_loop_2ms | 4 | shared_queue | 1/16 | 3.20 | 5.52 | 6.67 | 31.79 | 1.17 | 20.96 | 49.54 | 44.59 | 33.10 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 1/0 | 10.75 | 22.93 | 38.36 | 31.36 | 1.00 | 12.22 | 41.47 | 7.78 | 89.93 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 1/4 | 9.85 | 22.29 | 44.39 | 29.45 | 3.07 | 29.12 | 237.16 | 220.48 | 83.67 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 1/16 | 9.53 | 22.22 | 40.29 | 19.28 | 10.53 | 199.26 | 376.28 | 373.81 | 71.62 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 1/64 | 8.84 | 35.17 | 81.54 | 7.40 | 50.23 | 319.18 | 421.07 | 418.37 | 32.76 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 2/16 | 15.19 | 68.54 | 177.01 | 42.21 | 10.85 | 55.52 | 148.22 | 113.36 | 31.98 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 4/0 | 13.96 | 82.45 | 374.83 | 44.32 | 1.48 | 42.84 | 230.14 | 33.09 | 5.87 |
| wal_sync_normal | closed_loop_2ms | 15 | shared_queue | 1/16 | 8.48 | 39.65 | 187.54 | 53.59 | 12.86 | 1194.06 | 1303.94 | 1281.64 | 92.62 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 1/0 | 16.65 | 70.82 | 167.92 | 42.83 | 0.73 | 13.37 | 39.99 | 8.21 | 95.89 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 1/4 | 17.85 | 78.47 | 158.37 | 44.08 | 2.21 | 47.54 | 356.02 | 345.01 | 92.19 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 1/16 | 15.97 | 68.32 | 138.66 | 34.38 | 6.06 | 95.09 | 1438.11 | 1437.66 | 89.14 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 1/64 | 12.78 | 52.93 | 105.46 | 11.43 | 44.31 | 609.18 | 1012.91 | 1009.76 | 78.82 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 2/16 | 21.83 | 88.12 | 221.31 | 44.89 | 5.21 | 24.97 | 58.69 | 47.78 | 45.08 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 4/0 | 16.91 | 71.47 | 167.62 | 43.32 | 0.75 | 11.62 | 37.82 | 11.21 | 15.85 |
| wal_sync_normal | closed_loop_2ms | 30 | shared_queue | 1/64 | 9.46 | 29.71 | 73.05 | 61.35 | 51.95 | 579.60 | 698.19 | 696.67 | 87.76 |
| wal_sync_normal | paced_50ms | 4 | separate_queues | 1/0 | 1.65 | 2.69 | 3.48 | 0.07 | 0.66 | 2.13 | 12.12 | 0.71 | 51.31 |
| wal_sync_normal | paced_50ms | 4 | separate_queues | 1/4 | 1.70 | 3.05 | 4.16 | 0.07 | 0.80 | 2.43 | 48.63 | 42.31 | 0.72 |
| wal_sync_normal | paced_50ms | 4 | separate_queues | 1/16 | 2.00 | 3.43 | 4.20 | 0.00 | 0.87 | 3.45 | 53.34 | 37.29 | 0.00 |
| wal_sync_normal | paced_50ms | 4 | separate_queues | 1/64 | 1.95 | 3.39 | 4.28 | 0.14 | 0.86 | 3.31 | 53.60 | 40.20 | 0.00 |
| wal_sync_normal | paced_50ms | 4 | shared_queue | 1/16 | 1.82 | 3.49 | 4.21 | 0.72 | 0.86 | 2.97 | 50.02 | 35.30 | 0.36 |
| wal_sync_normal | paced_50ms | 15 | separate_queues | 1/0 | 4.65 | 7.58 | 9.53 | 0.12 | 1.10 | 4.07 | 11.47 | 3.53 | 76.38 |
| wal_sync_normal | paced_50ms | 15 | separate_queues | 1/4 | 3.99 | 5.92 | 7.22 | 0.10 | 1.84 | 4.94 | 72.99 | 62.03 | 29.46 |
| wal_sync_normal | paced_50ms | 15 | separate_queues | 1/16 | 4.69 | 7.60 | 9.20 | 0.06 | 2.76 | 58.96 | 79.08 | 76.32 | 6.38 |
| wal_sync_normal | paced_50ms | 15 | separate_queues | 1/64 | 4.53 | 7.67 | 9.18 | 0.04 | 3.11 | 56.97 | 74.51 | 73.17 | 0.00 |
| wal_sync_normal | paced_50ms | 15 | shared_queue | 1/16 | 4.67 | 7.57 | 9.97 | 0.53 | 2.90 | 53.42 | 79.04 | 77.41 | 6.12 |
| wal_sync_normal | paced_50ms | 30 | separate_queues | 1/0 | 6.99 | 11.63 | 15.57 | 0.10 | 1.45 | 5.69 | 15.52 | 4.00 | 83.01 |
| wal_sync_normal | paced_50ms | 30 | separate_queues | 1/4 | 7.24 | 12.00 | 17.32 | 0.13 | 2.95 | 10.31 | 91.20 | 81.06 | 57.64 |
| wal_sync_normal | paced_50ms | 30 | separate_queues | 1/16 | 7.52 | 15.65 | 24.11 | 0.12 | 7.12 | 105.00 | 240.03 | 234.79 | 32.82 |
| wal_sync_normal | paced_50ms | 30 | separate_queues | 1/64 | 6.83 | 13.06 | 19.87 | 0.08 | 10.31 | 111.36 | 136.21 | 135.88 | 5.78 |
| wal_sync_normal | paced_50ms | 30 | shared_queue | 1/64 | 7.31 | 13.00 | 15.89 | 2.01 | 10.18 | 102.01 | 190.70 | 189.38 | 7.08 |
| wal_sync_normal | paced_500ms | 4 | separate_queues | 1/0 | 1.07 | 1.84 | 2.28 | 0.00 | 0.70 | 1.67 | 15.66 | 0.13 | 8.64 |
| wal_sync_normal | paced_500ms | 4 | separate_queues | 1/4 | 1.08 | 2.02 | 3.88 | 0.00 | 0.76 | 1.49 | 4.91 | 1.37 | 0.00 |
| wal_sync_normal | paced_500ms | 4 | separate_queues | 1/16 | 1.11 | 2.30 | 3.40 | 0.00 | 0.71 | 1.47 | 5.07 | 1.23 | 0.00 |
| wal_sync_normal | paced_500ms | 4 | shared_queue | 1/16 | 1.12 | 4.96 | 14.15 | 0.00 | 0.73 | 7.36 | 9.23 | 6.69 | 0.00 |
| wal_sync_normal | paced_500ms | 15 | separate_queues | 1/0 | 1.36 | 2.42 | 3.04 | 0.00 | 0.61 | 1.41 | 14.32 | 1.02 | 31.00 |
| wal_sync_normal | paced_500ms | 15 | separate_queues | 1/4 | 1.50 | 2.79 | 3.44 | 0.00 | 0.73 | 1.78 | 16.83 | 1.81 | 0.00 |
| wal_sync_normal | paced_500ms | 15 | separate_queues | 1/16 | 1.50 | 2.80 | 3.33 | 0.00 | 0.70 | 2.00 | 38.68 | 11.88 | 0.00 |
| wal_sync_normal | paced_500ms | 15 | shared_queue | 1/16 | 1.25 | 2.34 | 5.54 | 0.00 | 0.64 | 1.78 | 29.43 | 14.12 | 0.00 |
| wal_sync_normal | paced_500ms | 30 | separate_queues | 1/0 | 1.85 | 3.54 | 6.08 | 0.00 | 0.70 | 2.72 | 12.54 | 2.13 | 47.02 |
| wal_sync_normal | paced_500ms | 30 | separate_queues | 1/4 | 1.87 | 4.53 | 7.44 | 0.00 | 0.85 | 3.52 | 93.70 | 54.95 | 4.36 |
| wal_sync_normal | paced_500ms | 30 | separate_queues | 1/16 | 1.98 | 4.53 | 11.20 | 0.00 | 0.86 | 8.88 | 70.40 | 69.59 | 0.00 |
| wal_sync_normal | paced_500ms | 30 | shared_queue | 1/16 | 2.10 | 4.06 | 4.76 | 0.00 | 1.00 | 17.32 | 95.59 | 81.26 | 0.00 |

## Limits of the measurement

- Part B models admission for a write family that does not exist yet in `listener.rs`; re-check after `1B` lands.
- `closed_loop_2ms` (30% writes, 6 overlapping slots per CLI) is an extreme upper bound; `paced_50ms` and `paced_500ms` show how depth drops under realistic tool-call cadence.
- Part B uses an indexed 50-row `SELECT` as search proxy; real Sky search latency is in S15.
