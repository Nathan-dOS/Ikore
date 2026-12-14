# F28 0B · M3 cost of measuring resources (2026-12-11)

Covers N119 and I39. Raw data: `f28-0b-m3-resource-cost-2026-12-11.json`. Every number in this file is read from that JSON by `f28_bench` (`--render-only` regenerates it).

## Criterion output (what the harness criterion returns)

Criterion: shortest interval of [250,500,1000,2000,5000] ms whose CPU share is within the budget (light modes 0.05% of one core, detailed 0.1%) and whose p99 sample latency is within 5% of the interval, at the largest measured count (15 Job Objects).

- `light_job_only` (`BasicAccounting` + `ExtendedLimit`, peak job memory): **250 ms**
- `light_live_sum` (adds `BasicProcessIdList` + `GetProcessMemoryInfo`, live memory per owner): **250 ms**
- `detailed` (adds `GetProcessTimes` per process, resource manager open): **250 ms**

## Proposed defaults (what 0B proposes to `2A`; Nathan approves)

Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written in the report; `design choice` = project decision with no series behind it (Nathan or `2A` can change it).

- `light_continuous_interval_ms` = **1000** [design choice]: the criterion would allow 250 ms; 1000 ms is a project choice (do not wake the host more often than admission decisions need); measured cost of `light_live_sum` at 1000 ms with 15 Job Objects (30 PIDs) is 0.0105% of one core, p99 305 µs; any interval from the criterion output upward fits the budget
- `detailed_interval_ms` = **500** [design choice]: the criterion would allow 250 ms; 500 ms is a project choice for the panel that is open and visible; measured cost of `detailed` at 500 ms with 15 Job Objects (30 PIDs) is 0.0202% of one core, p99 314 µs
- `ram_free_red_below_pct` = **10** [criterion]: the free-RAM reserve (percent of TOTAL RAM) used as the stability criterion in M2
- `ram_free_amber_below_pct` = **25** [design choice]: no series selects this edge; 2A can edit it
- `load_amber_from_pct_of_ceiling` = **60** [design choice]: no series selects this edge; M2 reports the measured foreground knee of the CPU-active profile separately; 2A can edit it
- `load_red_from_pct_of_ceiling` = **90** [design choice]: no series selects this edge; 2A can edit it

The criterion output and the proposed defaults **differ**: the criterion only says which intervals fit the CPU and latency budget (the shortest one fits); the proposed defaults are project choices inside that budget, with the reason on each line.

## Latency and CPU per sample

| mode | processes | pids seen | p50 µs | p95 µs | p99 µs | CPU µs/sample |
|---|---|---|---|---|---|---|
| light_job_only | 1 | 0 | 1.6 | 1.8 | 2.7 | 1.75 |
| light_live_sum | 1 | 2 | 5.8 | 9.1 | 37.8 | 6.27 |
| detailed | 1 | 2 | 6.3 | 6.8 | 7.6 | 6.68 |
| light_job_only | 5 | 0 | 6.5 | 11.0 | 40.3 | 6.97 |
| light_live_sum | 5 | 10 | 26.9 | 31.2 | 63.7 | 28.65 |
| detailed | 5 | 10 | 29.9 | 43.4 | 122.8 | 31.99 |
| light_job_only | 10 | 0 | 13.0 | 22.4 | 81.3 | 19.38 |
| light_live_sum | 10 | 20 | 86.4 | 106.1 | 171.6 | 78.16 |
| detailed | 10 | 20 | 98.9 | 167.1 | 283.6 | 96.82 |
| light_job_only | 15 | 0 | 20.5 | 23.5 | 80.5 | 23.72 |
| light_live_sum | 15 | 30 | 86.5 | 188.2 | 304.9 | 105.49 |
| detailed | 15 | 30 | 89.6 | 163.1 | 314.3 | 101.15 |

## Cost by sampling interval at 15 processes

| mode | interval ms | CPU % of 1 core | p99 % of interval |
|---|---|---|---|
| light_job_only | 250 | 0.0095% | 0.0322% |
| light_job_only | 500 | 0.0047% | 0.0161% |
| light_job_only | 1000 | 0.0024% | 0.0080% |
| light_job_only | 2000 | 0.0012% | 0.0040% |
| light_job_only | 5000 | 0.0005% | 0.0016% |
| light_live_sum | 250 | 0.0422% | 0.1220% |
| light_live_sum | 500 | 0.0211% | 0.0610% |
| light_live_sum | 1000 | 0.0105% | 0.0305% |
| light_live_sum | 2000 | 0.0053% | 0.0152% |
| light_live_sum | 5000 | 0.0021% | 0.0061% |
| detailed | 250 | 0.0405% | 0.1257% |
| detailed | 500 | 0.0202% | 0.0629% |
| detailed | 1000 | 0.0101% | 0.0314% |
| detailed | 2000 | 0.0051% | 0.0157% |
| detailed | 5000 | 0.0020% | 0.0063% |

## Paced confirmation

`{"interval_ms":250,"measured_cpu_pct_of_one_core":{"detailed":0.0,"light_job_only":0.0,"light_live_sum":0.0},"processes":15,"seconds":6}`

## Limits of the measurement

- Workers are idle `cli_fixture` processes, one Job Object each; on Windows, spawning a console binary with `CREATE_NO_WINDOW` also attaches a headless `conhost.exe` to the Job Object (`pids seen` is the exact PID count queried, typically 2 per worker).
- `light_job_only` reads `PeakJobMemoryUsed` (what `process_tree.rs` reads today); `light_live_sum` adds `BasicProcessIdList` + `GetProcessMemoryInfo` to report live current memory per owner as N119 requires.
- CPU per sample comes from `GetProcessTimes` (15.6 ms resolution) accumulated over a >= 500 ms burst so timer quantization stays small; the paced run at the shortest interval reads `0.0` because it stays under one 15.6 ms tick.
- The free-RAM edge of 10% is the reserve of the M2 stability criterion; the other color edges have no series behind them (labelled above).
