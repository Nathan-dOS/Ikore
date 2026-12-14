# F28 0B · M4 bridge queues with writes (2026-12-11)

Covers N148 (queue split is already Nathan's decision; M4 calibrates limits). Raw data: `f28-0b-m4-bridge-queues-2026-12-11.json`. Every number in this file is read from that JSON by `f28_bench` (`--render-only` regenerates it).

## Criterion output (minimum qualifying `(write_limit, write_depth)` per journal, pace, and clients)

Criterion: smallest (write_limit, write_depth) in separate_queues with median write refusal <= 0.1% and 0 SQLite errors (valid cell), ordered by (limit + depth, limit), per (journal_mode, pace, clients).

Cell validity: **96/96** valid cells (**0** invalid; 0 SQLite errors).

| journal | pace | 4 clients | 15 clients | 30 clients |
|---|---|---|---|---|
| rollback_delete_sync_full | closed_loop_2ms | [1,16] | null | null |
| rollback_delete_sync_full | paced_50ms | [1,16] | null | null |
| rollback_delete_sync_full | paced_500ms | [1,4] | null | null |
| wal_sync_normal | closed_loop_2ms | [1,16] | null | null |
| wal_sync_normal | paced_50ms | [1,16] | [1,64] | null |
| wal_sync_normal | paced_500ms | [1,4] | [1,4] | [1,16] |

## Proposed defaults (what 0B proposes to `1B`; Nathan approves)

Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written in the report; `design choice` = project decision with no series behind it.

- `search_max_in_flight_per_connection` = **4** [design choice]: keeps today's Sky per-connection search limit and immediate `sky_busy` refusal intact in its own family per N148
- `write_max_in_flight_host_wide` = **1** [design choice]: SQLite allows only one writer at a time; across valid WAL cells, `write_limit` values [1, 2] qualified (4-client `closed_loop_2ms` criterion = [1,16]), so serializing at `1` in the bridge instead of SQLite's busy handler is a project design choice
- `write_queue_depth_up_to_15_clis` = **64** [criterion]: from valid WAL cells (`96/96` total valid): criterion returns [1,4] at `paced_500ms`, [1,64] at `paced_50ms`, and null at `closed_loop_2ms` (6 overlapping calls/CLI)
- `write_queue_depth_up_to_30_clis` = **64** [design choice]: from valid WAL cells (`96/96` total valid): criterion returns [1,16] at `paced_500ms`, null at `paced_50ms`, and null at `closed_loop_2ms` (6 overlapping calls/CLI); monotonic with 15-CLI depth (64) and brings `paced_50ms` 30-CLI write refusal to 0.38% at 1/64
- `write_queue_timeout_ms` = **2000** [design choice]: keeps the existing unused `IpcListenerLimits::queue_timeout_ms` value (2000 ms); measured max write wait p99 across valid qualifying WAL cells is 102.8 ms (overall valid qualifying: 1569.2 ms)

## Fair separate vs. shared comparison (same per-connection immediate search refusal at limit 4)

Both topologies call the exact same search admission function (`depth = 0`, immediate refusal at `4` per connection) with overlapping client window `6`. Only writes change (sharing vs. not sharing the connection's 4-slot counter). Invalid pairs excluded: 0. Median of 3 rounds x 5 s:

| journal | pace | clients | write l/d | sep s p99 | shr s p99 | sep s ref% | shr s ref% | sep s fail | shr s fail | sep w p99 | shr w p99 | sep w ref% | shr w ref% | sep w fail | shr w fail |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| rollback_delete_sync_full | closed_loop_2ms | 4 | 1/16 | 534.67 | 433.23 | 49.53 | 64.85 | 0 | 0 | 1577.90 | 1097.54 | 0.00 | 62.54 | 0 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | 1/16 | 1129.58 | 625.75 | 63.19 | 75.06 | 0 | 0 | 1606.86 | 1293.43 | 79.85 | 89.62 | 0 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | 1/64 | 1558.70 | 938.04 | 35.26 | 86.89 | 0 | 0 | 1860.99 | 1706.35 | 66.57 | 93.17 | 0 | 0 |
| rollback_delete_sync_full | paced_50ms | 4 | 1/16 | 396.81 | 112.29 | 0.88 | 5.67 | 0 | 0 | 893.63 | 1021.04 | 0.00 | 4.74 | 0 | 0 |
| rollback_delete_sync_full | paced_50ms | 15 | 1/16 | 965.55 | 788.19 | 13.97 | 29.38 | 0 | 0 | 1380.81 | 1376.20 | 45.17 | 51.48 | 0 | 0 |
| rollback_delete_sync_full | paced_50ms | 30 | 1/64 | 1080.23 | 893.03 | 12.05 | 52.95 | 0 | 0 | 1481.27 | 1808.77 | 55.69 | 72.06 | 0 | 0 |
| rollback_delete_sync_full | paced_500ms | 4 | 1/16 | 5.86 | 13.59 | 0.00 | 0.00 | 0 | 0 | 20.80 | 14.91 | 0.00 | 0.00 | 0 | 0 |
| rollback_delete_sync_full | paced_500ms | 15 | 1/16 | 449.00 | 647.21 | 0.17 | 1.24 | 0 | 0 | 443.19 | 437.11 | 1.52 | 0.39 | 0 | 0 |
| rollback_delete_sync_full | paced_500ms | 30 | 1/16 | 656.23 | 855.25 | 0.87 | 2.85 | 0 | 0 | 489.66 | 672.74 | 6.28 | 13.56 | 0 | 0 |
| wal_sync_normal | closed_loop_2ms | 4 | 1/16 | 4.81 | 4.19 | 12.52 | 32.91 | 0 | 0 | 29.62 | 36.80 | 0.00 | 33.06 | 0 | 0 |
| wal_sync_normal | closed_loop_2ms | 15 | 1/16 | 27.29 | 21.09 | 22.93 | 45.22 | 0 | 0 | 168.61 | 171.54 | 67.19 | 71.90 | 0 | 0 |
| wal_sync_normal | closed_loop_2ms | 30 | 1/64 | 64.67 | 35.02 | 25.32 | 61.28 | 0 | 0 | 645.50 | 355.98 | 79.23 | 82.66 | 0 | 0 |
| wal_sync_normal | paced_50ms | 4 | 1/16 | 2.76 | 2.79 | 0.14 | 0.29 | 0 | 0 | 31.89 | 24.90 | 0.00 | 0.88 | 0 | 0 |
| wal_sync_normal | paced_50ms | 15 | 1/16 | 10.99 | 44.46 | 0.08 | 1.43 | 0 | 0 | 111.72 | 407.86 | 11.41 | 19.39 | 0 | 0 |
| wal_sync_normal | paced_50ms | 30 | 1/64 | 12.41 | 12.27 | 0.11 | 1.42 | 0 | 0 | 89.84 | 100.84 | 0.38 | 2.11 | 0 | 0 |
| wal_sync_normal | paced_500ms | 4 | 1/16 | 1.46 | 1.27 | 0.00 | 0.00 | 0 | 0 | 7.21 | 5.13 | 0.00 | 0.00 | 0 | 0 |
| wal_sync_normal | paced_500ms | 15 | 1/16 | 2.06 | 2.32 | 0.00 | 0.00 | 0 | 0 | 14.21 | 4.87 | 0.00 | 0.00 | 0 | 0 |
| wal_sync_normal | paced_500ms | 30 | 1/16 | 2.88 | 2.86 | 0.00 | 0.00 | 0 | 0 | 34.98 | 34.14 | 0.00 | 0.00 | 0 | 0 |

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

| journal | pace | clients | topology | write l/d | status | s p50 | s p95 | s p99 | s ref% | s fail | w p50 | w p95 | w p99 | w wait p99 | w ref% | w fail |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 1/0 | valid | 18.12 | 42.72 | 159.47 | 49.40 | 0 | 7.09 | 9.98 | 36.29 | 0.35 | 80.40 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 1/4 | valid | 65.12 | 185.65 | 677.51 | 62.84 | 0 | 18.96 | 32.44 | 63.47 | 47.29 | 29.50 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 1/16 | valid | 51.45 | 180.28 | 534.67 | 49.53 | 0 | 31.70 | 82.13 | 1577.90 | 1569.20 | 0.00 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 1/64 | valid | 64.70 | 237.70 | 974.82 | 55.81 | 0 | 27.50 | 64.55 | 1417.49 | 1388.80 | 0.00 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 2/16 | valid | 50.60 | 149.35 | 907.92 | 46.88 | 0 | 29.79 | 84.27 | 1330.28 | 1271.41 | 0.32 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | separate_queues | 4/0 | valid | 19.57 | 49.39 | 370.17 | 40.61 | 0 | 22.57 | 115.67 | 561.27 | 0.37 | 70.28 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 4 | shared_queue | 1/16 | valid | 19.30 | 66.27 | 433.23 | 64.85 | 0 | 17.93 | 50.48 | 1097.54 | 980.30 | 62.54 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 1/0 | valid | 55.11 | 100.31 | 437.16 | 72.87 | 0 | 16.42 | 25.53 | 37.18 | 2.21 | 97.07 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 1/4 | valid | 86.80 | 376.73 | 767.42 | 75.26 | 0 | 25.19 | 52.75 | 464.80 | 424.39 | 86.47 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 1/16 | valid | 72.35 | 356.62 | 1129.58 | 63.19 | 0 | 109.80 | 424.88 | 1606.86 | 1597.90 | 79.85 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 1/64 | valid | 23.04 | 345.20 | 490.50 | 3.38 | 0 | 433.63 | 1392.52 | 1442.25 | 1429.01 | 39.49 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 2/16 | valid | 67.10 | 267.74 | 717.96 | 58.72 | 0 | 112.12 | 469.29 | 1329.25 | 1321.46 | 80.40 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | separate_queues | 4/0 | valid | 53.60 | 86.37 | 459.04 | 66.31 | 0 | 48.18 | 316.05 | 655.32 | 0.65 | 96.39 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 15 | shared_queue | 1/16 | valid | 38.31 | 193.11 | 625.75 | 75.06 | 0 | 97.14 | 206.00 | 1293.43 | 1279.63 | 89.62 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 1/0 | valid | 85.82 | 322.76 | 586.99 | 80.84 | 0 | 15.93 | 18.03 | 76.04 | 1.43 | 98.19 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 1/4 | valid | 135.47 | 501.28 | 1201.59 | 84.16 | 0 | 26.05 | 50.18 | 245.25 | 62.70 | 92.94 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 1/16 | valid | 146.88 | 728.37 | 1374.95 | 83.14 | 0 | 103.75 | 435.53 | 1466.59 | 1461.92 | 91.28 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 1/64 | valid | 138.32 | 760.07 | 1558.70 | 35.26 | 0 | 452.51 | 1829.39 | 1860.99 | 1855.60 | 66.57 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 2/16 | valid | 151.14 | 757.87 | 1387.30 | 83.65 | 0 | 106.47 | 447.57 | 1181.48 | 1174.87 | 91.46 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | separate_queues | 4/0 | valid | 87.38 | 359.17 | 634.98 | 81.36 | 0 | 48.43 | 204.56 | 911.73 | 1.25 | 98.08 | 0 |
| rollback_delete_sync_full | closed_loop_2ms | 30 | shared_queue | 1/64 | valid | 70.31 | 365.98 | 938.04 | 86.89 | 0 | 413.98 | 1617.40 | 1706.35 | 1700.62 | 93.17 | 0 |
| rollback_delete_sync_full | paced_50ms | 4 | separate_queues | 1/0 | valid | 1.71 | 8.29 | 427.08 | 2.68 | 0 | 5.96 | 8.31 | 28.29 | 0.15 | 52.58 | 0 |
| rollback_delete_sync_full | paced_50ms | 4 | separate_queues | 1/4 | valid | 1.81 | 35.23 | 445.04 | 3.62 | 0 | 9.74 | 22.56 | 475.50 | 368.23 | 7.28 | 0 |
| rollback_delete_sync_full | paced_50ms | 4 | separate_queues | 1/16 | valid | 1.79 | 33.93 | 396.81 | 0.88 | 0 | 10.00 | 36.76 | 893.63 | 886.29 | 0.00 | 0 |
| rollback_delete_sync_full | paced_50ms | 4 | separate_queues | 1/64 | valid | 1.87 | 34.83 | 539.53 | 0.85 | 0 | 10.26 | 34.32 | 904.65 | 873.87 | 0.00 | 0 |
| rollback_delete_sync_full | paced_50ms | 4 | shared_queue | 1/16 | valid | 1.74 | 32.72 | 112.29 | 5.67 | 0 | 9.72 | 24.32 | 1021.04 | 786.25 | 4.74 | 0 |
| rollback_delete_sync_full | paced_50ms | 15 | separate_queues | 1/0 | valid | 5.24 | 34.47 | 297.97 | 2.91 | 0 | 9.70 | 16.82 | 19.87 | 0.42 | 87.00 | 0 |
| rollback_delete_sync_full | paced_50ms | 15 | separate_queues | 1/4 | valid | 40.45 | 258.28 | 784.86 | 19.21 | 0 | 24.04 | 48.96 | 397.92 | 382.83 | 57.84 | 0 |
| rollback_delete_sync_full | paced_50ms | 15 | separate_queues | 1/16 | valid | 38.30 | 352.78 | 965.55 | 13.97 | 0 | 102.91 | 375.70 | 1380.81 | 1375.54 | 45.17 | 0 |
| rollback_delete_sync_full | paced_50ms | 15 | separate_queues | 1/64 | valid | 34.25 | 320.99 | 606.91 | 2.70 | 0 | 273.21 | 1606.60 | 1629.70 | 1624.31 | 0.48 | 0 |
| rollback_delete_sync_full | paced_50ms | 15 | shared_queue | 1/16 | valid | 36.82 | 284.69 | 788.19 | 29.38 | 0 | 93.47 | 374.42 | 1376.20 | 1369.91 | 51.48 | 0 |
| rollback_delete_sync_full | paced_50ms | 30 | separate_queues | 1/0 | valid | 63.63 | 165.44 | 413.33 | 19.53 | 0 | 16.02 | 18.20 | 370.43 | 0.93 | 93.03 | 0 |
| rollback_delete_sync_full | paced_50ms | 30 | separate_queues | 1/4 | valid | 119.30 | 514.29 | 1349.03 | 39.03 | 0 | 25.70 | 52.11 | 496.06 | 418.91 | 73.09 | 0 |
| rollback_delete_sync_full | paced_50ms | 30 | separate_queues | 1/16 | valid | 113.74 | 618.69 | 1069.44 | 36.29 | 0 | 112.56 | 446.06 | 1079.45 | 1075.75 | 68.73 | 0 |
| rollback_delete_sync_full | paced_50ms | 30 | separate_queues | 1/64 | valid | 74.29 | 490.93 | 1080.23 | 12.05 | 0 | 452.95 | 1452.32 | 1481.27 | 1471.73 | 55.69 | 0 |
| rollback_delete_sync_full | paced_50ms | 30 | shared_queue | 1/64 | valid | 62.74 | 352.65 | 893.03 | 52.95 | 0 | 420.91 | 1752.71 | 1808.77 | 1803.17 | 72.06 | 0 |
| rollback_delete_sync_full | paced_500ms | 4 | separate_queues | 1/0 | valid | 0.79 | 1.24 | 16.46 | 0.00 | 0 | 5.51 | 12.09 | 34.47 | 0.18 | 5.08 | 0 |
| rollback_delete_sync_full | paced_500ms | 4 | separate_queues | 1/4 | valid | 0.75 | 1.33 | 32.19 | 0.00 | 0 | 5.86 | 11.92 | 129.28 | 10.41 | 0.00 | 0 |
| rollback_delete_sync_full | paced_500ms | 4 | separate_queues | 1/16 | valid | 0.74 | 1.22 | 5.86 | 0.00 | 0 | 5.38 | 11.26 | 20.80 | 12.63 | 0.00 | 0 |
| rollback_delete_sync_full | paced_500ms | 4 | shared_queue | 1/16 | valid | 0.77 | 1.56 | 13.59 | 0.00 | 0 | 5.78 | 13.16 | 14.91 | 10.16 | 0.00 | 0 |
| rollback_delete_sync_full | paced_500ms | 15 | separate_queues | 1/0 | valid | 1.12 | 34.03 | 142.42 | 0.00 | 0 | 5.32 | 8.62 | 29.17 | 0.07 | 33.09 | 0 |
| rollback_delete_sync_full | paced_500ms | 15 | separate_queues | 1/4 | valid | 1.12 | 286.48 | 649.26 | 0.49 | 0 | 6.02 | 18.72 | 580.31 | 451.59 | 6.42 | 0 |
| rollback_delete_sync_full | paced_500ms | 15 | separate_queues | 1/16 | valid | 1.17 | 270.67 | 449.00 | 0.17 | 0 | 6.67 | 354.85 | 443.19 | 432.31 | 1.52 | 0 |
| rollback_delete_sync_full | paced_500ms | 15 | shared_queue | 1/16 | valid | 1.20 | 236.12 | 647.21 | 1.24 | 0 | 6.41 | 318.58 | 437.11 | 406.58 | 0.39 | 0 |
| rollback_delete_sync_full | paced_500ms | 30 | separate_queues | 1/0 | valid | 1.70 | 210.33 | 392.74 | 0.16 | 0 | 5.97 | 9.90 | 89.33 | 0.26 | 55.53 | 0 |
| rollback_delete_sync_full | paced_500ms | 30 | separate_queues | 1/4 | valid | 1.96 | 305.59 | 483.75 | 0.59 | 0 | 10.82 | 34.56 | 479.65 | 208.38 | 14.11 | 0 |
| rollback_delete_sync_full | paced_500ms | 30 | separate_queues | 1/16 | valid | 1.99 | 427.22 | 656.23 | 0.87 | 0 | 10.71 | 387.12 | 489.66 | 480.27 | 6.28 | 0 |
| rollback_delete_sync_full | paced_500ms | 30 | shared_queue | 1/16 | valid | 2.36 | 512.69 | 855.25 | 2.85 | 0 | 12.16 | 252.18 | 672.74 | 657.23 | 13.56 | 0 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 1/0 | valid | 2.75 | 4.66 | 5.19 | 14.30 | 0 | 1.61 | 2.49 | 9.56 | 0.27 | 82.58 | 0 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 1/4 | valid | 2.74 | 4.48 | 5.02 | 13.12 | 0 | 0.66 | 1.87 | 27.49 | 24.11 | 29.91 | 0 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 1/16 | valid | 2.67 | 4.28 | 4.81 | 12.52 | 0 | 0.91 | 8.33 | 29.62 | 28.12 | 0.00 | 0 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 1/64 | valid | 2.67 | 4.26 | 4.70 | 12.67 | 0 | 0.98 | 12.62 | 38.58 | 37.95 | 0.00 | 0 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 2/16 | valid | 2.92 | 4.65 | 5.02 | 13.18 | 0 | 1.85 | 5.01 | 10.88 | 5.53 | 0.00 | 0 |
| wal_sync_normal | closed_loop_2ms | 4 | separate_queues | 4/0 | valid | 2.81 | 4.57 | 5.07 | 13.04 | 0 | 2.10 | 9.91 | 20.25 | 0.32 | 42.76 | 0 |
| wal_sync_normal | closed_loop_2ms | 4 | shared_queue | 1/16 | valid | 2.41 | 3.76 | 4.19 | 32.91 | 0 | 0.80 | 7.53 | 36.80 | 36.08 | 33.06 | 0 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 1/0 | valid | 12.73 | 20.44 | 25.52 | 44.53 | 0 | 0.92 | 6.84 | 28.59 | 0.25 | 91.38 | 0 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 1/4 | valid | 12.41 | 22.26 | 28.66 | 41.44 | 0 | 3.20 | 19.02 | 93.46 | 89.37 | 79.60 | 0 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 1/16 | valid | 10.55 | 20.52 | 27.29 | 22.93 | 0 | 10.40 | 90.23 | 168.61 | 166.42 | 67.19 | 0 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 1/64 | valid | 8.76 | 15.29 | 19.13 | 9.45 | 0 | 15.35 | 94.14 | 156.45 | 156.13 | 8.67 | 0 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 2/16 | valid | 12.59 | 20.75 | 26.44 | 26.61 | 0 | 8.59 | 24.26 | 69.94 | 42.60 | 36.47 | 0 |
| wal_sync_normal | closed_loop_2ms | 15 | separate_queues | 4/0 | valid | 12.76 | 22.19 | 28.34 | 43.06 | 0 | 2.39 | 36.48 | 174.76 | 0.50 | 86.82 | 0 |
| wal_sync_normal | closed_loop_2ms | 15 | shared_queue | 1/16 | valid | 8.67 | 15.69 | 21.09 | 45.22 | 0 | 7.86 | 108.88 | 171.54 | 169.13 | 71.90 | 0 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 1/0 | valid | 20.02 | 47.62 | 64.64 | 58.00 | 0 | 1.17 | 5.46 | 14.26 | 0.31 | 96.72 | 0 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 1/4 | valid | 22.72 | 51.15 | 69.54 | 60.13 | 0 | 8.31 | 18.79 | 59.00 | 39.17 | 94.30 | 0 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 1/16 | valid | 20.27 | 45.48 | 65.57 | 51.02 | 0 | 33.38 | 73.86 | 1632.06 | 1466.79 | 96.12 | 0 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 1/64 | valid | 23.00 | 45.74 | 64.67 | 25.32 | 0 | 49.03 | 301.76 | 645.50 | 644.04 | 79.23 | 0 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 2/16 | valid | 26.01 | 56.71 | 88.22 | 59.41 | 0 | 8.56 | 15.93 | 81.87 | 79.29 | 68.28 | 0 |
| wal_sync_normal | closed_loop_2ms | 30 | separate_queues | 4/0 | valid | 18.99 | 41.71 | 59.40 | 55.01 | 0 | 0.92 | 20.44 | 1787.68 | 0.34 | 97.89 | 0 |
| wal_sync_normal | closed_loop_2ms | 30 | shared_queue | 1/64 | valid | 10.45 | 22.98 | 35.02 | 61.28 | 0 | 49.97 | 243.77 | 355.98 | 354.98 | 82.66 | 0 |
| wal_sync_normal | paced_50ms | 4 | separate_queues | 1/0 | valid | 1.59 | 2.45 | 2.81 | 0.21 | 0 | 0.42 | 1.79 | 15.54 | 0.21 | 52.81 | 0 |
| wal_sync_normal | paced_50ms | 4 | separate_queues | 1/4 | valid | 1.59 | 2.40 | 2.81 | 0.07 | 0 | 0.57 | 1.56 | 38.95 | 26.48 | 1.42 | 0 |
| wal_sync_normal | paced_50ms | 4 | separate_queues | 1/16 | valid | 1.57 | 2.42 | 2.76 | 0.14 | 0 | 0.57 | 1.66 | 31.89 | 27.38 | 0.00 | 0 |
| wal_sync_normal | paced_50ms | 4 | separate_queues | 1/64 | valid | 1.59 | 2.40 | 2.72 | 0.07 | 0 | 0.58 | 1.62 | 31.41 | 22.51 | 0.00 | 0 |
| wal_sync_normal | paced_50ms | 4 | shared_queue | 1/16 | valid | 1.58 | 2.40 | 2.79 | 0.29 | 0 | 0.59 | 1.72 | 24.90 | 16.43 | 0.88 | 0 |
| wal_sync_normal | paced_50ms | 15 | separate_queues | 1/0 | valid | 3.81 | 5.95 | 7.02 | 0.13 | 0 | 0.64 | 3.45 | 5.83 | 0.45 | 80.22 | 0 |
| wal_sync_normal | paced_50ms | 15 | separate_queues | 1/4 | valid | 5.43 | 10.88 | 21.72 | 0.28 | 0 | 2.34 | 9.85 | 116.78 | 107.81 | 33.87 | 0 |
| wal_sync_normal | paced_50ms | 15 | separate_queues | 1/16 | valid | 4.93 | 8.68 | 10.99 | 0.08 | 0 | 2.90 | 80.13 | 111.72 | 110.98 | 11.41 | 0 |
| wal_sync_normal | paced_50ms | 15 | separate_queues | 1/64 | valid | 4.68 | 8.80 | 10.96 | 0.06 | 0 | 3.29 | 84.58 | 103.63 | 102.80 | 0.00 | 0 |
| wal_sync_normal | paced_50ms | 15 | shared_queue | 1/16 | valid | 5.26 | 17.26 | 44.46 | 1.43 | 0 | 3.32 | 105.58 | 407.86 | 406.98 | 19.39 | 0 |
| wal_sync_normal | paced_50ms | 30 | separate_queues | 1/0 | valid | 9.89 | 58.73 | 231.60 | 1.66 | 0 | 1.95 | 26.75 | 111.27 | 29.06 | 81.94 | 0 |
| wal_sync_normal | paced_50ms | 30 | separate_queues | 1/4 | valid | 9.56 | 29.90 | 54.03 | 0.64 | 0 | 3.38 | 30.06 | 109.82 | 90.66 | 56.99 | 0 |
| wal_sync_normal | paced_50ms | 30 | separate_queues | 1/16 | valid | 7.19 | 11.22 | 14.76 | 0.12 | 0 | 4.90 | 80.16 | 105.22 | 101.19 | 25.28 | 0 |
| wal_sync_normal | paced_50ms | 30 | separate_queues | 1/64 | valid | 6.93 | 9.99 | 12.41 | 0.11 | 0 | 6.88 | 73.26 | 89.84 | 89.28 | 0.38 | 0 |
| wal_sync_normal | paced_50ms | 30 | shared_queue | 1/64 | valid | 6.85 | 10.20 | 12.27 | 1.42 | 0 | 6.78 | 77.03 | 100.84 | 97.14 | 2.11 | 0 |
| wal_sync_normal | paced_500ms | 4 | separate_queues | 1/0 | valid | 0.64 | 1.06 | 1.23 | 0.00 | 0 | 0.42 | 0.73 | 11.14 | 0.13 | 9.68 | 0 |
| wal_sync_normal | paced_500ms | 4 | separate_queues | 1/4 | valid | 0.67 | 1.16 | 1.45 | 0.00 | 0 | 0.42 | 0.80 | 5.52 | 0.47 | 0.00 | 0 |
| wal_sync_normal | paced_500ms | 4 | separate_queues | 1/16 | valid | 0.65 | 1.07 | 1.46 | 0.00 | 0 | 0.44 | 0.97 | 7.21 | 0.99 | 0.00 | 0 |
| wal_sync_normal | paced_500ms | 4 | shared_queue | 1/16 | valid | 0.61 | 0.96 | 1.27 | 0.00 | 0 | 0.37 | 0.80 | 5.13 | 0.57 | 0.00 | 0 |
| wal_sync_normal | paced_500ms | 15 | separate_queues | 1/0 | valid | 0.95 | 1.85 | 2.27 | 0.00 | 0 | 0.41 | 0.88 | 11.95 | 0.20 | 29.86 | 0 |
| wal_sync_normal | paced_500ms | 15 | separate_queues | 1/4 | valid | 0.97 | 1.83 | 2.22 | 0.00 | 0 | 0.48 | 1.12 | 8.43 | 1.30 | 0.00 | 0 |
| wal_sync_normal | paced_500ms | 15 | separate_queues | 1/16 | valid | 0.93 | 1.73 | 2.06 | 0.00 | 0 | 0.47 | 1.16 | 14.21 | 1.23 | 0.00 | 0 |
| wal_sync_normal | paced_500ms | 15 | shared_queue | 1/16 | valid | 0.93 | 1.77 | 2.32 | 0.00 | 0 | 0.46 | 1.22 | 4.87 | 1.16 | 0.00 | 0 |
| wal_sync_normal | paced_500ms | 30 | separate_queues | 1/0 | valid | 1.41 | 2.44 | 2.85 | 0.00 | 0 | 0.47 | 1.83 | 8.99 | 0.14 | 50.73 | 0 |
| wal_sync_normal | paced_500ms | 30 | separate_queues | 1/4 | valid | 1.46 | 2.45 | 3.10 | 0.00 | 0 | 0.55 | 1.37 | 28.73 | 19.33 | 0.55 | 0 |
| wal_sync_normal | paced_500ms | 30 | separate_queues | 1/16 | valid | 1.48 | 2.45 | 2.88 | 0.00 | 0 | 0.54 | 1.65 | 34.98 | 25.39 | 0.00 | 0 |
| wal_sync_normal | paced_500ms | 30 | shared_queue | 1/16 | valid | 1.49 | 2.46 | 2.86 | 0.00 | 0 | 0.57 | 1.64 | 34.14 | 23.78 | 0.00 | 0 |

## Limits of the measurement

- Part B models admission for a write family that does not exist yet in `listener.rs`; re-check after `1B` lands.
- `closed_loop_2ms` (30% writes, 6 overlapping slots per CLI) is an extreme upper bound; `paced_50ms` and `paced_500ms` show how depth drops under realistic tool-call cadence.
- Part B uses an indexed 50-row `SELECT` as search proxy; real Sky search latency is in S15.
