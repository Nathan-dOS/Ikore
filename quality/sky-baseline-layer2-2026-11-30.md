# Sky Layer 2 baseline — 2026-11-30

## Supersedes

This report replaces the 2026-11-27 baseline and its fixture freeze. Three observations required a new experiment.

- The debug run overlapped Cargo validation. Only 123/420 native samples used vectors. Recall@10 was 80.4% with a vector and 37.5% on graph alone, yielding 50.83% in aggregate. Every graph-only native call took at least 1,520 ms against a 1,500 ms budget. Each scale delivered 30/30 graph-only samples. The 276 s median at 10,000 notes described that debug path. The old question-query ablation seldom reached its semantic query.
- The journal decision used a nearest-rank p95 from 15 mixed writes. One 2,000-row publication at 5,000 Stars moved WAL from contention-free reads to a preliminary DELETE verdict (167.2 versus 133.4 ms). WAL had a lower median write (25.7 versus 36.2 ms), a lower read p99 (0.51 versus 14.8 ms) and qualified at 50,000 Stars.
- Roughly 8,900 of 10,760 mock lines were literal tables. The twelve workflows reused an admission template. Facts were one sentence, with median length 70 and maximum 99. Questions often differed only in the name of the counter. Sharing a growing project also increased pulse inputs from about 19,800 to 25,700 tokens.

## Frozen corpus

Commit **f79baee55539c6e2b2b42d1852f36c798ced8662** froze manifest SHA-256 **c73f27de75a24a22c2b43f5dfcc0bdda95bbd1d1c44688c36774328bf4c5a4c8** before measurement. Both vaults contain 298 identical fact texts in 96 notes across twelve parcel features. The six-language mock has 11,947 physical source/test lines and 8,296 qualifying lines under the diversity gate. The longest matching pair of normalized feature files shares 30.87% of the smaller file. The code includes directed conveyor routing, two-dimensional offcuts, time-ordered handovers, tariff-prefix lookup, invoice allocation and beneficiary settlement.

Fact length has a median of 202.5 characters and a maximum of 378. 266 entries have two or three sentences and 36 exceed 300 characters. The reference labels 28 cross-feature confusable pairs. Each question category has twelve examples. Among 72 answerable questions, 24 omit the feature name and its direct hints, and 12 require multiple features. No question copies five contiguous target words. 70/84 have maximum target Jaccard below 0.2, with unanswered questions excluded from the numerator.

## Product retrieval

Both shadow modes receive the correct **feature and stage from the question label**, including questions whose prose omits the feature. The native mode embeds the worker's ordinary query. The question mode substitutes the question text at the existing bench hook. The third condition uses the **native query with adaptive On**, an off-default ablation limited to line hit and context precision. All cases use the real worker and a deterministic provider boundary. The measured product settings are the designated YAML graph RAG with the pinned model enabled, the default shadow policy, the 1,500 ms deadline and the existing file limits. No timeout or file-budget tuning was applied.

| Metric | Native · labelled feature/stage | Question · labelled feature/stage | Native adaptive On · off-default ablation | Sky |
| --- | --- | --- | --- | --- |
| Vector share | 5/420 (1.19%) | 4/420 (0.95%) | — | Pending 4d / 5 |
| Recall@5 | 1.39% | 1.39% | — | Pending 4d / 5 |
| Recall@10 | 55.09% | 55.09% | — | Pending 4d / 5 |
| Recall@all | 73.80% | 72.69% | — | Pending 4d / 5 |
| Context precision | 2.86% | 2.82% | 2.67% | Pending 4d / 5 |
| MRR | 0.116 | 0.116 | — | Pending 4d / 5 |
| nDCG@10 | 0.206 | 0.206 | — | Pending 4d / 5 |
| Tokens | 1,560.836 | 1,561.855 | — | Pending 4d / 5 |
| Tokens per relevant hit | 1,428.040 | 1,432.289 | — | Pending 4d / 5 |
| File hit | 88.89% | 88.89% | — | Pending 4d / 5 |
| Line hit | 0.00% | 0.00% | 11.11% | Pending 4d / 5 |
| Correct refusal | 0.00% | 0.00% | — | Pending 4d / 5 |
| Tokens on unanswered questions | 1,569.667 | 1,569.667 | — | Pending 4d / 5 |
| Mean maximum unanswered similarity | — | — | — | Pending 4d / 5 |
| Maximum unanswered similarity | — | — | — | Pending 4d / 5 |
| Latency p50 / p95 (ms) | 1,931.0 / 2,052.0 | 1,943.0 / 2,116.0 | — | Pending 4d / 5 |
| Peak MiB (shared phase process) | 102.08 | 102.08 | — | Pending 4d / 5 |

### Strategy within each shadow condition

| Metric | Native · yaml_graph | Native · yaml_graph_rag | Question · yaml_graph | Question · yaml_graph_rag |
| --- | --- | --- | --- | --- |
| Samples / share | 415 / 98.81% | 5 / 1.19% | 416 / 99.05% | 4 / 0.95% |
| Recall@5 | 1.41% | 0.00% | 1.40% | 0.00% |
| Recall@10 | 55.59% | 20.00% | 55.43% | 25.00% |
| Recall@all | 73.43% | 100.00% | 73.22% | 25.00% |
| Context precision | 2.85% | 3.90% | 2.84% | 0.73% |
| MRR | 0.117 | 0.087 | 0.116 | 0.042 |
| nDCG@10 | 0.208 | 0.071 | 0.207 | 0.089 |
| Tokens | 1,564.723 | 1,238.200 | 1,565.721 | 1,159.750 |
| Tokens per relevant hit | 1,431.382 | 1,238.200 | 1,431.382 | 1,690.000 |
| File hit | 88.73% | 100.00% | 88.76% | 100.00% |
| Line hit | 0.00% | 0.00% | 0.00% | 0.00% |
| Correct refusal | 0.00% | — | 0.00% | — |
| Tokens on unanswered questions | 1,569.667 | — | 1,569.667 | — |
| Mean maximum unanswered similarity | — | — | — | — |
| Maximum unanswered similarity | — | — | — | — |
| Latency p50 / p95 (ms) | 1,932.0 / 2,073.0 | 1,173.0 / 1,339.0 | 1,943.0 / 2,117.0 | 1,164.0 / 1,285.0 |

The vector path ran on only five native samples and four question-query samples, all on Q008 and Q009. The worker exhausted its deadline on the other 415 native and 416 question-query samples. The equal aggregate Recall@10 of 55.09% therefore characterizes delivery under the default deadline. The vector subset covers too few distinct questions to rank the two query formulations. All three reference subsets below used graph alone in both modes.

Percentages use successful samples within the mode. Recall, ranks and file/line hits use their eligible subsets as recorded in each metric's n. Query-gateway observations distinguish deadline exhaustion, failed/empty embeddings, and a returned embedding with no similarity. The raw sample also retains the worker's adaptive trace. The recorded fallback counts were Native — timeout 415. Question — timeout 416. The paired process peaked at 102.08 MiB across setup and the three conditions.

### Reference subsets

| Mode | Subset | Samples | Vector share | R@5 | R@10 | R@all | MRR | Precision | p50 / p95 ms |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Native | Confusable targets | 95 | 0/95 (0.00%) | 5.26% | 78.95% | 80.70% | 0.202 | 5.11% | 1,931.0 / 2,090.0 |
| Native | Across features | 60 | 0/60 (0.00%) | 0.00% | 55.56% | 61.11% | 0.143 | 6.32% | 1,943.0 / 2,087.0 |
| Native | No feature hint | 120 | 0/120 (0.00%) | 4.17% | 50.00% | 87.50% | 0.137 | 3.35% | 1,930.0 / 2,076.0 |
| Question | Confusable targets | 95 | 0/95 (0.00%) | 5.26% | 78.95% | 80.70% | 0.202 | 5.11% | 1,941.0 / 2,128.0 |
| Question | Across features | 60 | 0/60 (0.00%) | 0.00% | 55.56% | 61.11% | 0.143 | 6.32% | 1,941.0 / 2,081.0 |
| Question | No feature hint | 120 | 0/120 (0.00%) | 4.17% | 50.00% | 87.50% | 0.137 | 3.35% | 1,940.0 / 2,060.0 |

These overlapping slices select whole questions. The raw summary includes every metric and strategy fraction within each slice. One discarded repetition precedes five measured repetitions per question and mode. The shadow pair alternates order with question and repetition. The On condition rotates through three positions. Latency is the worker's retrieval trace before generation. Nearest-rank percentiles operate on individual samples.

The scoring unit is the first literal appearance of a distinct fact in delivered order. Context precision also credits visible code excerpts spanning the labelled fingerprint line. File hits accept visible frontmatter paths and snippet paths. Only snippets can supply a line hit. Token estimates round character counts divided by four upward. Missing similarities and ratios without an eligible observation remain null in the raw data.

## Legacy scale

| N | Mode | Indexed | Index (s) | SQLite MiB | Vector share | p50 / p95 ms | Peak MiB |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | Native | 100 | 62.72 | 3.61 | 0/15 (0.00%) | 1,602.0 / 1,764.0 | 29.43 |
| 100 | Question | 100 | 62.72 | 3.61 | 0/15 (0.00%) | 1,615.0 / 2,220.0 | 29.43 |
| 1000 | Native | 1000 | 551.60 | 13.88 | 0/15 (0.00%) | 7,020.0 / 7,573.0 | 47.63 |
| 1000 | Question | 1000 | 551.60 | 13.88 | 0/15 (0.00%) | 7,058.0 / 7,202.0 | 47.63 |
| 10000 | Native | 10000 | 6,574.50 | 117.10 | 0/15 (0.00%) | 241,026.0 / 260,635.0 | 126.14 |
| 10000 | Question | 10000 | 6,574.50 | 117.10 | 0/15 (0.00%) | 238,621.0 / 278,958.0 | 126.14 |

| N | Mode | Strategy | Samples | Share | Recall@10 | p50 / p95 ms | Fallbacks by reason |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | Native | yaml_graph | 15 | 100.00% | 100.00% | 1,602.0 / 1,764.0 | timeout 15 |
| 100 | Question | yaml_graph | 15 | 100.00% | 100.00% | 1,615.0 / 2,220.0 | timeout 15 |
| 1000 | Native | yaml_graph | 15 | 100.00% | 100.00% | 7,020.0 / 7,573.0 | timeout 15 |
| 1000 | Question | yaml_graph | 15 | 100.00% | 100.00% | 7,058.0 / 7,202.0 | timeout 15 |
| 10000 | Native | yaml_graph | 15 | 100.00% | 100.00% | 241,026.0 / 260,635.0 | timeout 15 |
| 10000 | Question | yaml_graph | 15 | 100.00% | 100.00% | 238,621.0 / 278,958.0 | timeout 15 |

At N = 100, graph-only supplied 30/30 samples (100.00%). At N = 1,000, graph-only supplied 30/30 samples (100.00%). At N = 10,000, graph-only supplied 30/30 samples (100.00%). Each fresh index uses the unchanged synthetic generator, three district questions, one discarded repetition and five measured pairs. The 100, 1,000 and 10,000 notes contain 598, 5,998 and 59,998 Stars and 327, 3,171 and 30,870 directed Lines. Their configurations include one cluster of degree 30, three of degree 60 and ten of degree 90, respectively. Index time includes workspace setup and waiting for embeddings. Database size uses SQLite page count and page size. Peak memory covers the phase executable.

## SQLite S15-db

Fifteen readers issue FTS5, active-Star and vector-BLOB lookups on a fresh local Windows database for each round. Each writer schedules 300 batches of 256 rows at 200 ms intervals and twelve 2,000-row generation publications at five-second intervals. The start order alternates over three rounds per journal and size. Each table cell is the **median of three round statistics [minimum, maximum]**. The raw data retain the write timings by family, schedule, and a lossless nanosecond histogram of successful reads for each round.

| Measure | 5,000 · DELETE | 5,000 · WAL | 50,000 · DELETE | 50,000 · WAL |
| --- | --- | --- | --- | --- |
| Successful reads | 403,600 [374,762, 409,376] | 573,811 [571,026, 575,748] | 379,563 [362,963, 381,823] | 555,880 [547,485, 561,703] |
| Successful reads/s | 6,697.6 [6,215.7, 6,783.3] | 9,547.1 [9,495.0, 9,571.2] | 6,255.8 [5,987.9, 6,335.4] | 9,243.5 [9,099.3, 9,334.1] |
| Duration (s) | 60.29 [60.26, 60.35] | 60.14 [60.10, 60.15] | 60.62 [60.27, 60.67] | 60.17 [60.14, 60.18] |
| Read p50 (ms) | 0.198 [0.192, 0.203] | 0.065 [0.065, 0.067] | 0.278 [0.273, 0.290] | 0.088 [0.086, 0.092] |
| Read p95 (ms) | 0.883 [0.865, 0.887] | 0.216 [0.213, 0.220] | 1.113 [1.104, 1.154] | 0.548 [0.521, 0.579] |
| Read p99 (ms) | 23.643 [22.524, 24.953] | 0.366 [0.349, 0.367] | 23.533 [23.031, 24.660] | 0.872 [0.800, 0.897] |
| Batch count per round | 300 [300, 300] | 300 [300, 300] | 300 [300, 300] | 300 [300, 300] |
| Batch p50 (ms) | 48.643 [47.196, 61.501] | 17.502 [17.268, 34.498] | 52.986 [52.423, 53.684] | 27.349 [24.140, 30.327] |
| Batch p95 (ms) | 76.635 [73.835, 92.136] | 60.360 [60.253, 74.853] | 94.021 [87.504, 128.451] | 70.072 [69.449, 71.795] |
| Batch p99 (ms) | 479.171 [460.233, 515.859] | 73.957 [73.596, 98.048] | 478.313 [388.379, 578.400] | 85.806 [76.568, 142.599] |
| Publication count per round | 12 [12, 12] | 12 [12, 12] | 12 [12, 12] | 12 [12, 12] |
| Publication p50 (ms) | 167.080 [143.052, 185.707] | 84.788 [75.865, 101.255] | 197.180 [194.013, 204.334] | 102.046 [90.606, 106.721] |
| Publication p95 (ms) | 296.899 [222.849, 481.325] | 129.079 [121.076, 170.082] | 571.444 [227.403, 603.267] | 154.638 [153.632, 428.326] |
| Publication p99 (ms) | 296.899 [222.849, 481.325] | 129.079 [121.076, 170.082] | 571.444 [227.403, 603.267] | 154.638 [153.632, 428.326] |
| Cumulative lock wait (ms) | 4,866.328 [4,768.380, 5,752.608] | 0.000 [0.000, 0.000] | 4,810.512 [4,710.738, 6,537.559] | 0.000 [0.000, 0.000] |
| Busy callbacks | 3,165 [3,081, 3,726] | 0 [0, 0] | 3,095 [3,072, 4,322] | 0 [0, 0] |
| Contention episodes | 1,380 [1,311, 1,584] | 0 [0, 0] | 1,220 [1,114, 1,492] | 0 [0, 0] |
| Timeout expirations | 0 [0, 0] | 0 [0, 0] | 0 [0, 0] | 0 [0, 0] |

Pooling the raw writes across rounds gives 900 batches and 36 publications per size and journal. The pooled publication p95 is the 35th ordered observation. The decision table compares the median of the three round statistics and shows which measures cross each rule.

| Stars | Journal | Write family | Writes in 3 rounds | p50 ms | p95 ms | p99 ms |
| --- | --- | --- | --- | --- | --- | --- |
| 5000 | DELETE | batch | 900 | 51.171 | 82.984 | 512.706 |
| 5000 | DELETE | publication | 36 | 165.274 | 423.870 | 481.325 |
| 5000 | WAL | batch | 900 | 22.640 | 69.740 | 83.826 |
| 5000 | WAL | publication | 36 | 90.258 | 129.079 | 170.082 |
| 50000 | DELETE | batch | 900 | 53.093 | 90.833 | 504.010 |
| 50000 | DELETE | publication | 36 | 197.180 | 578.677 | 603.267 |
| 50000 | WAL | batch | 900 | 27.558 | 70.464 | 85.806 |
| 50000 | WAL | publication | 36 | 101.900 | 154.638 | 428.326 |

| Stars | ≥20% benefit | Literal | Regressions | With tolerance | Regressions beyond noise |
| --- | --- | --- | --- | --- | --- |
| 5000 | yes | WAL | — | WAL | — |
| 50000 | yes | WAL | — | WAL | — |
| Both | — | WAL | — | WAL | — |

The common benefit test requires at least 20% lower read p95 or cumulative lock wait. The literal reading counts any worsening in the measured latencies, contention, expirations or successful read throughput. The tolerance reading flags a worsening only when it exceeds 10% of the DELETE median and the greater of the two journals' within-size round ranges in the same units. At a zero reference a positive change must still exceed the absolute range. Operation counts and duration document the workload. The choice of reading remains open under 2-Q5. The final journal choice belongs to the full bridge S15 after 4e.

## Embeddings

Model nomic-embed-text:137m-v1.5-fp16, manifest SHA-256 0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f, 768 finite components. The same Nomic query/document prefix and bytes were submitted individually and in batches.

| Text | Inputs | Batch | Minimum cosine | p1 | Median | ≥0.9999 |
| --- | --- | --- | --- | --- | --- | --- |
| questions | 84 | 15 | 0.9999999999999998 | 0.9999999999999998 | 1 | True |
| questions | 84 | 32 | 0.9999999999999998 | 0.9999999999999998 | 1 | True |
| stars | 2000 | 15 | 0.9999999999999998 | 0.9999999999999998 | 1 | True |
| stars | 2000 | 32 | 0.9999999999999998 | 0.9999999999999998 | 1 | True |

| Operation | Timed repeats | Median ms |
| --- | --- | --- |
| batch_15 | 5 | 710.706 |
| cold | 5 | 365.649 |
| parallel_15 | 5 | 739.393 |
| reindex_16 | 5 | 4,554.381 |
| reindex_32 | 5 | 4,468.837 |
| warm | 5 | 55.496 |

The timing alternatives cover the same fifteen questions or 96 documents. Cold trials explicitly unload the model. Each embedding phase began with a discarded request using a ten-minute keep-alive. Product gateway calls inherit the verified server setting of 5m0s. E7 used ten minutes and zero for its cold control.

## Pulsations and mutations

| Feature | Prior pulses | Turns | Input tokens | Output tokens | Elapsed ms | Endpoint |
| --- | --- | --- | --- | --- | --- | --- |
| intake | 0 | 6 | 24727 | 625 | 20,356.7 | done |
| weighing | 0 | 6 | 27974 | 627 | 20,064.9 | done |
| sorting | 0 | 6 | 25805 | 668 | 18,685.0 | done |
| packing | 0 | 6 | 25874 | 644 | 18,770.5 | done |
| dispatch | 0 | 6 | 25679 | 631 | 18,486.7 | done |
| tracking | 0 | 6 | 25766 | 658 | 19,616.7 | done |
| customs | 0 | 6 | 25810 | 651 | 18,616.6 | done |
| delivery | 0 | 6 | 24918 | 699 | 19,071.4 | done |
| returns | 0 | 6 | 25776 | 661 | 18,495.2 | done |
| claims | 0 | 6 | 25775 | 658 | 19,186.3 | done |
| billing | 0 | 6 | 25194 | 675 | 18,427.4 | done |
| remittance | 0 | 6 | 28688 | 640 | 21,831.7 | done |

| Stage | Turns | Input tokens | Output tokens | Median job ms |
| --- | --- | --- | --- | --- |
| Intake | 12 | 39088 | 384 | 2,256.5 |
| SPECIFICATION | 12 | 79861 | 1353 | 2,766.0 |
| Contract | 12 | 41677 | 1271 | 2,582.5 |
| Code | 12 | 47737 | 1374 | 3,474.0 |
| Test | 12 | 52410 | 2598 | 3,368.0 |
| Integrator | 12 | 51213 | 857 | 2,488.5 |

All twelve project IDs are distinct. The host created a new database, project and full materialized checkout for each task. Total input ranged from 24,727 to 28,688 tokens per task, with 24,727 on the first and 28,688 on the last. The Code and Test roles used the cli_fixture bridge. The other stages used deterministic loopback responses. The raw file contains actual stage-job durations and turn token counts. Stage totals exclude queue and checkpoint time.

Legacy file references retained the target in 49/61 independent patches. The 12 file moves left the old file without the target. The expected states and CO-R14 suggestion are frozen oracles for 4b. The real CLI had zero new invocations in this correction. Historical endpoints and the original capped runbook remain available at the pre-correction commit.

### Historical headless CLI runbook

At commit 673baac the later authenticated attempt reached a Contract stage-failure checkpoint in 142.05 s after five terminal invocations. Neither historical attempt completed the pulsation. The raw data preserve both attempts from that revision.

The first trial parked at an Intake fallback before a canonical terminal slot existed in the headless project. The follow-up uses the normal project terminal-slot initializer. The raw file distinguishes both attempts. Reproduce it on the benchmark host from the repository root with the pinned model available in Ollama. Check the existing session with `claude auth status --json`. With an already authenticated session, build the executable as above and run `.\scripts\sky-baseline.ps1 -Phase live -OutputDirectory target/sky-live-replay`. The runner creates an isolated mock and submits the first frozen task. Preserve both the endpoint and the child memory file. Stop at the recorded fallback if the host cannot execute the selected profile. A total of three live tasks is the Layer 2 cap.

## Reproduction and pending slices

Use the workspace release profile with LTO and one codegen unit. The machine JSON lists the AC state, sleep inhibition, Windows suspend/resume events, competing-build observations, and child working set for every accepted phase. Each accepted window ran on AC with zero sleep/resume events and zero observed competing builds. The machine file also records 2 discarded measurement windows. The first retrieval attempt lost external power during question 76 of 84. Its timings and scores were excluded in full.

During the first 10,000-note run, Windows entered Modern Standby when the lid closed. The legacy embedding index stopped at 1,919 notes. The runner discarded that entire attempt and restarted with a fresh checkout and index. The machine record preserves the six power events for that rejected window.

```powershell
cargo build --release --locked -p ikore-test-support --features sky-baseline --example sky_baseline --bin cli_fixture
.\scripts\sky-baseline.ps1 -Phase retrieval -OutputDirectory target/sky-layer2-release
```

Two independent exports reproduced 567 byte-identical files and the same Git HEAD across 37 fixture commits. Rust, Python, JavaScript, TypeScript/TSX, C and C# mock suites passed. The host used the installed TypeScript compiler with Node, MSVC for C, and Roslyn with the .NET 8 runtime for C#. The generator and reference tests finished in 7.70 s in a separate cached run. All 10 validation commands passed. The raw JSON lists the exit status and elapsed time for each. Source commits and machine details accompany the individual phase windows.

The first full-suite run failed in the core's adaptive On expansion test. It expected three documents and received one. The core-only suite passed, as did all three isolated repetitions with the original deadline. The gate table reflects the subsequent full-suite result. The raw report preserves the earlier exit status.

Sky relocation awaits 4b. Retrieval, ablations and index scale await 4d and the comparison in Layer 5. Pulsation transport and full concurrent S15 await 4e. Layer 5 must reuse this manifest or repeat the baseline. Candidate relation labels remain in facts.yaml, and both vaults represent the additional destinations with the permitted link type.
