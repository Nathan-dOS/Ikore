# F28 0B · M5 background priority, EcoQoS, CPU cap and star-repair batch (2026-12-11)

Covers N153 and N154. Raw data: `f28-0b-m5-background-2026-12-11.json`. Every number in this file is read from that JSON by `f28_bench` (`--render-only` regenerates it).

## Criterion output (what the harness criterion returns)

Criterion: largest scenario/cap where ALL repetitions keep foreground event p99 within 25% of the median no-background p99 (2.26 ms); scenarios whose repetitions disagree are marked inconclusive and excluded.

- Repetitions per scenario: **3** (alternating order); pre-run external system CPU (`GetSystemTimes`, no background): median **21.60%**, max **82.81%**.
- Best overall scenario by background throughput: **`below_normal_cap_50`**
- Max qualifying N153 cap (`below_normal_eco_qos_cap_*`): **75%**
- Max qualifying non-EcoQoS cap (`below_normal_cap_*`, non-hybrid proxy): **50%**
- Inconclusive scenarios (excluded from recommendations): `["below_normal","below_normal_cap_12","below_normal_cap_75","below_normal_eco_qos"]`

## Proposed defaults (what 0B proposes to `2A`/`3E`; Nathan approves, `F28-Q3`)

Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written in the report; `design choice` = project decision with no series behind it.

- `background_policy` = **BelowNormal + EcoQoS + shared Job Object CPU hard cap** [design choice]: normative N153 policy; neither uncapped `below_normal` (inconclusive) nor uncapped `below_normal_eco_qos` (inconclusive) passed all repetitions within 25% tolerance (this run does not support claiming uncapped priority alone suffices); `eco_qos` alone was pass; `normal_cap_*` passed at [12]% and failed at [25, 50, 75]%; passing caps: `below_normal_cap_*` = [25, 50]%, `below_normal_eco_qos_cap_*` = [12, 25, 50, 75]%; inconclusive scenarios excluded from recommendations: ["below_normal", "below_normal_cap_12", "below_normal_cap_75", "below_normal_eco_qos"]
- `background_cpu_cap_pct` = **50** [design choice]: on this hybrid CPU, `BelowNormal + EcoQoS` alone holds background at 45.96% of machine CPU (E-cores), so caps >= 50% do not bite under `EcoQoS` (criterion max passing cap: 75% for `below_normal_eco_qos_cap_*`, 50% for `below_normal_cap_*` without `EcoQoS`); `50%` is a project choice (`below_normal_eco_qos_cap_50` verdict=pass, bg 44.82% / fg p99 1.03x base; `below_normal_cap_50` without `EcoQoS` verdict=pass, bg 49.51% / fg p99 1.14x base) — Nathan chooses in F28-Q3 and `2A` makes it editable
- `star_repair_batch_max_stars` = **provisional (confirm in 3E/6A)** [design choice]: host briefing assembly + reply validation cost 2.01 ms p99 at 200 Sky corpus Stars (measured) and are not the bottleneck; final cap depends on model context accuracy

The criterion output and the proposed cap **differ**: on this hybrid CPU, `EcoQoS` already limits background to the E-cores (46.0%), so higher caps do not bite; the proposed default cap is a labelled `design choice`.

## Foreground impact (16 background processes at 100% duty, 3 alternating repetitions)

| scenario | verdict | reps ok | pre-run sys CPU | bg cores | bg % machine | event p50 ms | event p99 med [min-max] ms | p99 vs base med [min-max] | wake late p99 ms |
|---|---|---|---|---|---|---|---|---|---|
| no background | baseline | 3/3 | 22.09% (max 24.12%) | - | - | 1.74 | 2.26 [2.15-2.45] | 1.00 | 0.61 |
| normal | fail | 0/3 | 25.78% (max 30.12%) | 6.24 | 78.04% | 2.39 | 64.41 [60.18-66.72] | 28.56 [26.68-29.58] | 80.03 |
| below_normal | inconclusive | 2/3 | 38.28% (max 39.45%) | 6.29 | 78.61% | 2.52 | 2.80 [2.76-2.94] | 1.24 [1.22-1.30] | 0.53 |
| eco_qos | pass | 3/3 | 26.38% (max 31.47%) | 3.70 | 46.25% | 1.72 | 2.24 [2.24-2.47] | 1.00 [0.99-1.09] | 0.68 |
| below_normal_eco_qos | inconclusive | 2/3 | 23.44% (max 41.02%) | 3.68 | 45.96% | 1.70 | 2.32 [2.17-3.80] | 1.03 [0.96-1.68] | 0.58 |
| normal_cap_12 | pass | 3/3 | 22.66% (max 41.80%) | 1.00 | 12.51% | 1.77 | 2.71 [2.46-2.74] | 1.20 [1.09-1.21] | 28.55 |
| below_normal_cap_12 | inconclusive | 2/3 | 18.80% (max 58.43%) | 0.99 | 12.43% | 1.81 | 2.49 [2.45-7.18] | 1.10 [1.08-3.19] | 0.60 |
| below_normal_eco_qos_cap_12 | pass | 3/3 | 24.90% (max 29.69%) | 0.98 | 12.30% | 1.76 | 2.46 [2.44-2.46] | 1.09 [1.08-1.09] | 0.61 |
| normal_cap_25 | fail | 0/3 | 20.70% (max 23.44%) | 2.04 | 25.47% | 1.82 | 29.10 [21.96-31.50] | 12.90 [9.74-13.97] | 45.28 |
| below_normal_cap_25 | pass | 3/3 | 22.83% (max 23.05%) | 2.04 | 25.52% | 1.85 | 2.52 [2.48-2.55] | 1.12 [1.10-1.13] | 0.61 |
| below_normal_eco_qos_cap_25 | pass | 3/3 | 20.70% (max 24.80%) | 2.03 | 25.36% | 1.74 | 2.45 [2.44-2.49] | 1.08 [1.08-1.10] | 0.60 |
| normal_cap_50 | fail | 0/3 | 21.09% (max 21.96%) | 4.10 | 51.20% | 2.28 | 52.20 [43.39-52.32] | 23.14 [19.24-23.20] | 59.06 |
| below_normal_cap_50 | pass | 3/3 | 20.31% (max 22.66%) | 3.96 | 49.51% | 2.22 | 2.57 [2.56-2.58] | 1.14 [1.14-1.14] | 0.56 |
| below_normal_eco_qos_cap_50 | pass | 3/3 | 18.55% (max 23.55%) | 3.59 | 44.82% | 1.71 | 2.32 [2.22-2.47] | 1.03 [0.98-1.10] | 0.60 |
| normal_cap_75 | fail | 0/3 | 20.78% (max 38.67%) | 5.94 | 74.24% | 2.52 | 57.80 [57.49-60.88] | 25.63 [25.49-26.99] | 67.60 |
| below_normal_cap_75 | inconclusive | 1/3 | 21.03% (max 82.81%) | 5.64 | 70.50% | 2.54 | 2.98 [2.79-3.52] | 1.32 [1.24-1.56] | 0.54 |
| below_normal_eco_qos_cap_75 | pass | 3/3 | 15.75% (max 25.00%) | 3.75 | 46.87% | 1.72 | 2.17 [2.09-2.39] | 0.96 [0.93-1.06] | 0.62 |

## `star-repair` batch cost (no model; provisional until `3E`/`6A`)

Per-Star bytes: Sky corpus Stars p50 = 580.00 B / p99 = 760.00 B; repo markdown sections p50 = 1044.00 B / p99 = 9727.00 B.

| source | stars/batch | briefing B | ~tokens (B/4) | build p99 µs | validate p99 µs |
|---|---|---|---|---|---|
| sky_stars | 1 | 600 | 150 | 4.10 | 0.70 |
| sky_stars | 5 | 2879 | 720 | 23.50 | 2.20 |
| sky_stars | 10 | 5702 | 1426 | 62.30 | 5.10 |
| sky_stars | 25 | 13894 | 3474 | 224.80 | 15.20 |
| sky_stars | 50 | 28164 | 7041 | 333.70 | 66.70 |
| sky_stars | 100 | 56430 | 14108 | 1070.60 | 93.10 |
| sky_stars | 200 | 114899 | 28725 | 1854.10 | 154.20 |
| docs_md | 1 | 1480 | 370 | 2.50 | 0.70 |
| docs_md | 5 | 9582 | 2396 | 23.10 | 2.20 |
| docs_md | 10 | 14473 | 3619 | 42.00 | 3.60 |
| docs_md | 25 | 31915 | 7979 | 109.80 | 11.60 |
| docs_md | 50 | 79737 | 19935 | 229.30 | 35.10 |
| docs_md | 100 | 148041 | 37011 | 583.30 | 81.10 |
| docs_md | 200 | 296321 | 74081 | 1012.60 | 104.30 |

## Limits of the measurement

- The foreground is a synthetic event (2 ms CPU unit every 20 ms), not GPUI paint/GPU; it isolates scheduler contention and wake-up lateness.
- Caps are percent of total logical CPUs, as `JOBOBJECT_CPU_RATE_CONTROL_INFORMATION` defines; `2A` should apply `JOB_OBJECT_LIMIT_PRIORITY_CLASS` on the Job Object so descendants inherit `BelowNormal`.
- This machine uses a hybrid P/E-core CPU (Intel Core Ultra 7 258V): `below_normal_cap_*` without `EcoQoS` approximates a non-hybrid CPU, though thread scheduling still runs on hybrid silicon.
- Pre-run system CPU is sampled with `GetSystemTimes` right before each repetition so external machine load cannot hide behind the table.
- Without a real model call, `star-repair` batch size remains provisional until `3E`/`6A`.
