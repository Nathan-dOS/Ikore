# F28 0B · M2 ceiling of simultaneous CLIs (2026-12-11)

Covers N150 and R12. Raw data: `f28-0b-m2-cli-ceiling-2026-12-11.json`. No provider, no quota: `cli_fixture` workers and real `ikore-mcp` bridges only. Every number in this file is read from that JSON by `f28_bench` (`--render-only` regenerates it); the sweep was measured once and is not repeated by the review correction.

## Measured: largest stable number of units per synthetic profile

| profile | RSS MB | duty % | max stable units | why the sweep ended |
|---|---|---|---|---|
| light_64mb_idle | 64 | 0 | 60 | end of the sweep at 60 units; never saturated |
| medium_192mb_duty5 | 192 | 5 | 50 | RAM reserve: level 60 not started (available 5164 MB, projected 2040 MB); no degradation seen |
| heavy_384mb_duty20 | 384 | 20 | 30 | RAM reserve: level 35 not started (available 3666 MB, projected 1980 MB); no degradation seen |
| cpu_active_128mb_duty60 | 128 | 60 | 15 | saturated: first unstable level 20 units (failed: foreground) |

Baseline (idle machine) p99: foreground 2.4 ms, bridge 0.6 ms, database write 171.0 ms.

## Criterion output

a level is stable when free RAM stays >= 10% of total RAM, foreground p99 <= max(1.5x idle, 16.67 ms), bridge round-trip p99 <= max(5.0x idle, 15.0 ms) with 0 failures, and database write p99 <= 500.0 ms with 0 failures; the ceiling is the largest level whose smaller levels are all stable.

## Proposed defaults (what 0B proposes to `2A`/`1B`; Nathan approves)

Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written in the report; `design choice` = project decision with no series behind it.

- `max_stable_units__light_64mb_idle` = **60** [measured]: end of the sweep at 60 units; never saturated
- `max_stable_units__medium_192mb_duty5` = **50** [measured]: RAM reserve: level 60 not started (available 5164 MB, projected 2040 MB); no degradation seen
- `max_stable_units__heavy_384mb_duty20` = **30** [measured]: RAM reserve: level 35 not started (available 3666 MB, projected 1980 MB); no degradation seen
- `max_stable_units__cpu_active_128mb_duty60` = **15** [measured]: saturated: first unstable level 20 units (failed: foreground)
- `cpu_foreground_knee_units` = **8** [criterion]: first level of `cpu_active_128mb_duty60` where the foreground p99 exceeds 1.5x the idle p99 (2.4 ms): 8 units = 53% of the stable ceiling of 15
- `ram_reserve_pct_of_total_ram` = **10.0** [criterion]: reserve of the stability criterion, percent of TOTAL RAM = 3224 MiB of 32238 MiB; the sweep started with about 15038 MiB free (the rest of the RAM was already in use)
- `cli_ceiling_options` = **A: dynamic RAM admission only, with 8 active CPU-heavy units as the early CPU warning (measured 1.5x foreground knee; max stable CPU-heavy ceiling = 15) | B: dynamic RAM admission plus an editable fixed cap of 30** [design choice]: the cap of 30 is the measured ceiling of ONE synthetic profile (`heavy_384mb_duty20` = 30) picked because its weights resemble a Node CLI, which is an assumption (real CLIs not measured, F28-Q2); the largest stable count of the other profiles is higher (see the measured lines), so a fixed cap is not the machine limit (N150 asks for the largest number the machine sustains)
- `cli_ceiling_suggestion` = **B** [design choice]: without measured weights per real CLI the RAM admission cannot predict a new CLI's footprint, so an editable cap is a safety net until F28-Q2 is answered; A is equally valid and closer to N150 once weights exist
- `listener_max_connections` = **64** [design choice]: the default of 32 is below the 60 bridges measured stable (bridge p99 0.3-0.6 ms, 1 MiB each); the value itself is a project choice with headroom over the measured counts

The listener default `max_connections` is 32; the harness raised it to 128 so the listener itself did not cap the sweep.

### Two forms of the ceiling for `2A` (`F28-Q4`, Nathan chooses)

- **A:** dynamic admission by free RAM only, with the measured CPU knee as a warning (no fixed number).
- **B:** dynamic admission by free RAM **and** a fixed editable cap.

## Per level

| profile | units | stable | min free RAM MB | worker MB | bridge MB | workers cores | bridge p99 ms | fg p99 ms | db write p99 ms | db failures |
|---|---|---|---|---|---|---|---|---|---|---|
| light_64mb_idle | 4 | true | 14775.2 | 65.1 | 1.0 | 0.0 | 0.5 | 2.6 | 47.3 | 0 |
| light_64mb_idle | 8 | true | 14477.6 | 65.1 | 1.0 | 0.0 | 0.5 | 2.4 | 14.6 | 0 |
| light_64mb_idle | 10 | true | 14356.9 | 65.1 | 1.0 | 0.0 | 0.6 | 2.8 | 7.3 | 0 |
| light_64mb_idle | 15 | true | 14006.7 | 65.1 | 1.0 | 0.0 | 0.6 | 2.5 | 18.5 | 0 |
| light_64mb_idle | 20 | true | 13662.1 | 65.1 | 1.0 | 0.0 | 0.6 | 2.4 | 17.6 | 0 |
| light_64mb_idle | 25 | true | 13310.7 | 65.1 | 1.0 | 0.0 | 0.6 | 2.5 | 12.2 | 0 |
| light_64mb_idle | 30 | true | 12975.2 | 65.0 | 1.0 | 0.0 | 0.6 | 2.4 | 13.6 | 0 |
| light_64mb_idle | 35 | true | 12621.7 | 65.0 | 1.0 | 0.0 | 0.5 | 2.6 | 27.2 | 0 |
| light_64mb_idle | 40 | true | 12271.4 | 65.0 | 1.0 | 0.0 | 0.5 | 2.8 | 7.8 | 0 |
| light_64mb_idle | 50 | true | 11576.6 | 65.0 | 1.0 | 0.0 | 0.6 | 2.4 | 12.3 | 0 |
| light_64mb_idle | 60 | true | 10878.4 | 65.0 | 1.0 | 0.0 | 0.6 | 2.5 | 14.2 | 0 |
| medium_192mb_duty5 | 4 | true | 14228.0 | 193.3 | 1.0 | 0.2 | 0.5 | 2.5 | 18.3 | 0 |
| medium_192mb_duty5 | 8 | true | 13466.5 | 193.3 | 1.0 | 0.4 | 0.5 | 2.6 | 24.3 | 0 |
| medium_192mb_duty5 | 10 | true | 13072.6 | 193.3 | 1.0 | 0.5 | 0.6 | 3.0 | 149.0 | 0 |
| medium_192mb_duty5 | 15 | true | 12082.9 | 193.3 | 1.0 | 0.7 | 0.5 | 2.8 | 15.2 | 0 |
| medium_192mb_duty5 | 20 | true | 11072.0 | 193.3 | 1.0 | 1.0 | 0.6 | 2.8 | 29.1 | 0 |
| medium_192mb_duty5 | 25 | true | 10091.3 | 193.3 | 1.0 | 1.2 | 0.5 | 2.7 | 15.5 | 0 |
| medium_192mb_duty5 | 30 | true | 9058.1 | 193.3 | 1.0 | 1.4 | 0.5 | 3.2 | 8.7 | 0 |
| medium_192mb_duty5 | 35 | true | 8104.0 | 193.3 | 1.0 | 1.7 | 0.6 | 3.1 | 10.6 | 0 |
| medium_192mb_duty5 | 40 | true | 7114.7 | 193.3 | 1.0 | 1.9 | 0.6 | 2.8 | 66.1 | 0 |
| medium_192mb_duty5 | 50 | true | 5143.1 | 193.3 | 1.0 | 2.4 | 0.5 | 3.2 | 96.2 | 0 |
| heavy_384mb_duty20 | 4 | true | 13433.5 | 385.7 | 1.0 | 0.8 | 0.5 | 2.7 | 7.7 | 0 |
| heavy_384mb_duty20 | 8 | true | 11884.4 | 385.7 | 1.0 | 1.6 | 0.5 | 3.7 | 14.0 | 0 |
| heavy_384mb_duty20 | 10 | true | 11118.0 | 385.7 | 1.0 | 2.0 | 0.5 | 3.1 | 13.8 | 0 |
| heavy_384mb_duty20 | 15 | true | 9132.2 | 385.7 | 1.0 | 2.8 | 0.4 | 4.2 | 14.4 | 0 |
| heavy_384mb_duty20 | 20 | true | 7218.2 | 385.7 | 1.0 | 3.8 | 0.4 | 4.3 | 14.1 | 0 |
| heavy_384mb_duty20 | 25 | true | 5271.8 | 385.7 | 1.0 | 4.7 | 0.4 | 4.8 | 24.1 | 0 |
| heavy_384mb_duty20 | 30 | true | 3314.5 | 385.7 | 1.0 | 5.2 | 0.4 | 8.1 | 44.4 | 0 |
| cpu_active_128mb_duty60 | 4 | true | 16043.0 | 129.2 | 1.0 | 2.3 | 0.5 | 3.5 | 14.8 | 0 |
| cpu_active_128mb_duty60 | 8 | true | 15515.5 | 129.2 | 1.0 | 4.4 | 0.4 | 5.0 | 10.7 | 0 |
| cpu_active_128mb_duty60 | 10 | true | 15239.5 | 129.2 | 1.0 | 5.4 | 0.4 | 6.1 | 13.2 | 0 |
| cpu_active_128mb_duty60 | 15 | true | 14583.8 | 129.2 | 1.0 | 5.8 | 0.3 | 16.6 | 35.2 | 0 |
| cpu_active_128mb_duty60 | 20 | false | 14021.5 | 129.2 | 1.0 | 5.8 | 0.3 | 22.9 | 218.3 | 0 |
| cpu_active_128mb_duty60 | 25 | false | 13367.8 | 129.2 | 1.0 | 5.8 | 0.4 | 36.4 | 101.1 | 0 |

## Limits of the measurement

- The four profiles are synthetic; `cli_fixture` cannot tell Node from Rust. Only the CPU-active profile saturated on CPU; the others ended at the end of the sweep or at the RAM-reserve projection, not by degradation (see the stop reasons).
- The free-RAM reserve is 10% of the TOTAL RAM (3224 MiB of 32238 MiB); the sweep started with about 15038 MiB free, so about half of the RAM was already in use by other programs (the ceiling depends on what is open).
- The database writer of the stability criterion ran against the rollback journal (the mode M1 proposes to replace), and its idle-baseline p99 (171.0 ms) is higher than most levels (noise), so the `<= 500.0 ms` limit barely discriminates between levels.
- Synthetic workers hold constant RSS and CPU duty; real model sessions spike during local build/test commands and sit near 0% CPU while waiting on the model.
- The search index is empty: the bridge round trip measures pipe, framing and dispatch.
- Free RAM is sampled every 100 ms across the whole window.
