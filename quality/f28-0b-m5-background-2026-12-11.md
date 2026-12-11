# F28 0B · M5 background priority, EcoQoS, CPU cap and star-repair batch (2026-12-11)

Covers N153 and N154. Raw data: `f28-0b-m5-background-2026-12-11.json`. Every number in this file is read from that JSON by `f28_bench` (`--render-only` regenerates it).

## Criterion output (what the harness criterion returns)

Criterion: largest qualifying scenario/cap keeping foreground event p99 within 25% of the no-background p99 (4.10 ms).

- Best overall scenario by background throughput: **`below_normal_cap_75`**
- Max qualifying N153 cap (`below_normal_eco_qos_cap_*`): **75%**
- Max qualifying non-EcoQoS cap (`below_normal_cap_*`, non-hybrid proxy): **75%**

## Proposed defaults (what 0B proposes to `2A`/`3E`; Nathan approves, `F28-Q3`)

Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written in the report; `design choice` = project decision with no series behind it.

- `background_policy` = **BelowNormal + EcoQoS + shared Job Object CPU hard cap** [design choice]: normative N153 policy; measured data show `BelowNormal` (with or without EcoQoS) is what protects foreground latency, whereas a CPU cap alone without `BelowNormal` fails the 25% tolerance
- `background_cpu_cap_pct` = **50** [design choice]: on this hybrid CPU, `BelowNormal + EcoQoS` alone already caps background at 30.78% of machine CPU (E-cores), so caps >= 50% do not bite under EcoQoS (criterion returns 75% for `below_normal_eco_qos_cap_*` and 75% for `below_normal_cap_*` without EcoQoS); `50%` is a project choice (`below_normal_eco_qos_cap_50` measured bg 30.86% / fg p99 0.91x base; without EcoQoS `below_normal_cap_50` measured bg 40.62% / fg p99 1.10x base) — Nathan chooses in F28-Q3 and `2A` makes it editable
- `star_repair_batch_max_stars` = **provisional (confirm in 3E/6A)** [design choice]: host briefing assembly + reply validation cost 2.54 ms p99 at 200 Sky corpus Stars (measured) and are not the bottleneck; final cap depends on model context accuracy

The criterion output and the proposed cap **differ**: on this hybrid CPU, `EcoQoS` already limits background to the E-cores (30.8%), so higher caps do not bite; the proposed default cap is a labelled `design choice`.

## Foreground impact (16 background processes at 100% duty)

| scenario | bg cores | bg % machine | event p50 ms | event p99 ms | p99 vs base | wake late p99 ms |
|---|---|---|---|---|---|---|
| no background | - | - | 2.68 | 4.10 | 1.00 | 0.83 |
| normal | 3.72 | 46.47% | 13.92 | 151.61 | 37.02 | 2036.60 |
| below_normal | 3.34 | 41.77% | 2.95 | 20.58 | 5.03 | 9.93 |
| eco_qos | 2.95 | 36.87% | 12.26 | 37.35 | 9.12 | 126.71 |
| below_normal_eco_qos | 2.46 | 30.78% | 2.99 | 5.14 | 1.25 | 1.37 |
| normal_cap_12 | 0.93 | 11.57% | 3.18 | 19.55 | 4.77 | 44.11 |
| below_normal_cap_12 | 0.93 | 11.67% | 3.12 | 10.21 | 2.49 | 3.66 |
| below_normal_eco_qos_cap_12 | 0.94 | 11.77% | 2.98 | 4.12 | 1.01 | 0.81 |
| normal_cap_25 | 1.97 | 24.58% | 3.11 | 56.07 | 13.69 | 105.14 |
| below_normal_cap_25 | 1.94 | 24.22% | 2.94 | 4.37 | 1.07 | 0.90 |
| below_normal_eco_qos_cap_25 | 2.07 | 25.83% | 2.80 | 4.02 | 0.98 | 0.76 |
| normal_cap_50 | 3.50 | 43.69% | 3.76 | 74.56 | 18.21 | 221.94 |
| below_normal_cap_50 | 3.25 | 40.62% | 2.93 | 4.49 | 1.10 | 0.68 |
| below_normal_eco_qos_cap_50 | 2.47 | 30.86% | 2.94 | 3.72 | 0.91 | 0.95 |
| normal_cap_75 | 4.00 | 50.02% | 10.87 | 108.57 | 26.51 | 809.99 |
| below_normal_cap_75 | 4.13 | 51.66% | 2.90 | 3.45 | 0.84 | 0.63 |
| below_normal_eco_qos_cap_75 | 3.09 | 38.67% | 2.88 | 3.57 | 0.87 | 0.64 |

## `star-repair` batch cost (no model; provisional until `3E`/`6A`)

Per-Star bytes: Sky corpus Stars p50 = 580.00 B / p99 = 760.00 B; repo markdown sections p50 = 1044.00 B / p99 = 9727.00 B.

| source | stars/batch | briefing B | ~tokens (B/4) | build p99 µs | validate p99 µs |
|---|---|---|---|---|---|
| sky_stars | 1 | 600 | 150 | 4.90 | 0.70 |
| sky_stars | 5 | 2879 | 720 | 76.50 | 4.60 |
| sky_stars | 10 | 5702 | 1426 | 61.60 | 4.80 |
| sky_stars | 25 | 13894 | 3474 | 216.70 | 12.50 |
| sky_stars | 50 | 28164 | 7041 | 470.90 | 40.80 |
| sky_stars | 100 | 56430 | 14108 | 1127.40 | 143.50 |
| sky_stars | 200 | 114899 | 28725 | 2399.40 | 140.90 |
| docs_md | 1 | 1480 | 370 | 3.30 | 0.70 |
| docs_md | 5 | 9582 | 2396 | 23.70 | 3.00 |
| docs_md | 10 | 14473 | 3619 | 66.70 | 5.20 |
| docs_md | 25 | 31915 | 7979 | 133.40 | 27.40 |
| docs_md | 50 | 79737 | 19935 | 356.30 | 39.50 |
| docs_md | 100 | 148041 | 37011 | 692.40 | 72.70 |
| docs_md | 200 | 296321 | 74081 | 1627.60 | 150.50 |

## Limits of the measurement

- The foreground is a synthetic event (2 ms CPU unit every 20 ms), not GPUI paint/GPU; it isolates scheduler contention and wake-up lateness.
- Caps are percent of total logical CPUs, as `JOBOBJECT_CPU_RATE_CONTROL_INFORMATION` defines; `2A` should apply `JOB_OBJECT_LIMIT_PRIORITY_CLASS` on the Job Object so descendants inherit `BelowNormal`.
- This machine uses a hybrid P/E-core CPU (Intel Core Ultra 7 258V): `below_normal_cap_*` without `EcoQoS` approximates a non-hybrid CPU, though thread scheduling still runs on hybrid silicon.
- Without a real model call, `star-repair` batch size remains provisional until `3E`/`6A`.
