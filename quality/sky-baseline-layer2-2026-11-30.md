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
| Recall@5 *(not comparable without caveat)* | 1.39% | 1.39% | — | Pending 4d / 5 |
| Recall@10 | 55.09% | 55.09% | — | Pending 4d / 5 |
| Recall@all | 73.80% | 72.69% | — | Pending 4d / 5 |
| Context precision | 2.86% | 2.82% | 2.67% | Pending 4d / 5 |
| MRR *(not comparable without caveat)* | 0.116 | 0.116 | — | Pending 4d / 5 |
| nDCG@10 *(not comparable without caveat)* | 0.206 | 0.206 | — | Pending 4d / 5 |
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
| Recall@5 *(not comparable without caveat)* | 1.41% | 0.00% | 1.40% | 0.00% |
| Recall@10 | 55.59% | 20.00% | 55.43% | 25.00% |
| Recall@all | 73.43% | 100.00% | 73.22% | 25.00% |
| Context precision | 2.85% | 3.90% | 2.84% | 0.73% |
| MRR *(not comparable without caveat)* | 0.117 | 0.087 | 0.116 | 0.042 |
| nDCG@10 *(not comparable without caveat)* | 0.208 | 0.071 | 0.207 | 0.089 |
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

| Mode | Subset | Samples | Vector share | R@5 | R@10 | R@all | MRR *(not comparable without caveat)* | Precision | p50 / p95 ms |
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

## Legacy deadline diagnosis

Phase `legacy-graph-cost` (commit `1307b23`, release build with LTO, no Ollama or embedding index) directly timed `ikore_core::workspace_service::get_context_candidates` and `get_context_candidates_with_expansion` using a dedicated `VaultIndexCache::default()` and the exact feature, stage, scope, candidate-limit (24 legacy, 48 adaptive) and expansion (depths 1–3, beam width 8) requests built by `retrieve_context_candidates`. Each checkout ran 1 discarded warmup followed by 24 measured repetitions on `retrieval` (97 Markdown files read: 96 corpus notes plus `README.md`), 20 on `scale-100` (100 notes) and `scale-1000` (1,000 notes), and 5 on `scale-10000` (10,000 notes).

| Checkout | Notes read | Reps | Cold refresh p50 / p95 ms (mean/note) | Warm legacy p50 / p95 ms (mean/note) | Warm depth 1 p50 / p95 ms | Warm depth 2 p50 / p95 ms | Warm depth 3 p50 / p95 ms | Shadow 4-call sum p50 / p95 ms (mean/note) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| retrieval | 97 | 24 | 258.05 / 317.54 (2.724/n) | 231.95 / 252.62 (2.380/n) | 228.98 / 259.75 | 232.48 / 253.58 | 230.71 / 252.68 | 921.99 / 1,019.17 (9.599/n) |
| scale-100 | 100 | 20 | 269.79 / 280.53 (2.775/n) | 240.85 / 256.27 (2.462/n) | 242.16 / 265.52 | 241.68 / 264.39 | 245.07 / 265.94 | 973.78 / 1,034.84 (9.850/n) |
| scale-1000 | 1000 | 20 | 4,007.58 / 4,383.07 (4.110/n) | 3,770.94 / 4,321.03 (3.900/n) | 3,754.88 / 4,646.34 | 3,758.86 / 4,192.66 | 3,765.36 / 4,333.70 | 14,970.48 / 17,475.30 (15.681/n) |
| scale-10000 | 10000 | 5 | 282,787.13 / 288,625.84 (28.363/n) | 276,205.64 / 281,960.19 (27.220/n) | 275,618.93 / 288,331.00 | 272,621.73 / 298,826.29 | 272,071.94 / 282,490.70 | 1,091,380.14 / 1,151,608.17 (109.460/n) |

In `retrieve_context_candidates` (`agent_runtime.rs:1518–1546`), the loop over depths 1–3 breaks immediately once `started.elapsed() >= 1,500 ms`. On `retrieval` and `scale-100`, all four calls execute; on `scale-1000` and `scale-10000`, the baseline shadow traces recorded `stoppedReason: "legacy"` on 15/15 samples in both modes because the first (`warm_legacy`) call alone exceeded 1,500 ms, skipping depths 1–3. The comparison below evaluates the isolated timing of the calls actually executed under the 1,500 ms guard against the baseline `elapsedMs` traces:

| Checkout | Shadow calls before 1.5 s break | Isolated p50 (ms) | Baseline elapsedMs p50 native / question (ms) | Explained % native / question | Gap native / question (ms) | 80% rule verdict |
| --- | --- | --- | --- | --- | --- | --- |
| retrieval | 4 calls | 921.99 | 1,908.0 / 1,920.0 | 48.32% / 48.02% | 986.0 / 998.0 | Below 80% (partial) |
| scale-100 | 4 calls | 973.78 | 1,582.0 / 1,594.0 | 61.55% / 61.09% | 608.2 / 620.2 | Below 80% (partial) |
| scale-1000 | 1 call | 3,770.94 | 6,997.0 / 7,028.0 | 53.89% / 53.66% | 3,226.1 / 3,257.1 | Below 80% (partial) |
| scale-10000 | 1 call | 276,205.64 | 240,925.0 / 238,525.0 | 114.64% / 115.80% | -35,280.6 / -37,680.6 | Confirmed (≥80%) |

- **80% confirmation verdict:** **Not fully confirmed against the morning baseline at `N ≤ 1,000`**, and **confirmed at `N = 10,000`**. On `retrieval`, the 4-call isolated sum (921.99 ms p50) explains **48.3% / 48.0%** of the baseline `elapsedMs` p50 (1,908 / 1,920 ms), leaving **986.0 / 998.0 ms** unexplained. On `scale-100`, the 4-call sum (973.78 ms) explains **61.6% / 61.1%** of baseline `elapsedMs` (1,582 / 1,594 ms; gap 608.2 / 620.2 ms). On `scale-1000`, the single executed call (3,770.94 ms) explains **53.9% / 53.7%** of morning baseline `elapsedMs` (6,997 / 7,028 ms; gap 3,226.1 / 3,257.1 ms), although it explains **96.0% / 94.9%** of same-evening `scale-1000-off` `elapsedMs` (3,927 / 3,972 ms, also 1 call with zero Ollama calls). On `scale-10000`, the single executed call (276,205.64 ms; 4-call sum 1,091,380.14 ms) is **114.6% / 115.8%** of baseline `elapsedMs` (240,925 / 238,525 ms), confirming the cause at `N = 10,000`.
- **What is confirmed versus what remains unexplained:** Direct measurement confirms that `VaultIndexCache` skips only YAML reparsing — warm refreshes still re-read every Markdown file (~2.38 ms/note at 97 notes, ~2.46 ms/note at 100, ~3.90 ms/note at 1,000, ~27.22 ms/note at 10,000), almost matching cold refreshes (~2.72–28.36 ms/note). Repeating that refresh 4× in `shadow` consumes >920 ms even in isolation, and eliminating the 3 extra refreshes (`AdaptiveContextMode::Off` in Part B) immediately restored **100.00%** vector usage on `retrieval` and `scale-100`. However, the remaining gap against the morning baseline at `N ≤ 1,000` is not explained by isolated `get_context_candidates*` timings alone. Two observable host/runtime factors were present without being isolated further: (1) a ~1.78× run-to-run shift on the exact same single-call `scale-1000` worker path between the morning shadow window (6,997 ms) and the evening `off` window (3,927 ms), and (2) ~105–201 ms per call of additional worker/runtime overhead (`spawn_blocking`, `WorkspaceWatcher`, and Ollama/SQLite work when vectors run). No single unmeasured root cause is assumed for that residual gap.
- **Host security and temp path (read-only):** `Get-MpComputerStatus` recorded Windows Defender `RealTimeProtectionEnabled: true`, `OnAccessProtectionEnabled: true`, `BehaviorMonitorEnabled: true`, `AntivirusEnabled: true`, `AMServiceEnabled: true`, and `IsTamperProtected: true`. `IsolatedTestEnvironment` creates its temporary checkouts under `%LOCALAPPDATA%\Temp\.tmp*` (local system NTFS volume). All four new phase windows ran on continuous AC power with sleep inhibited, zero Windows suspend/resume events, and zero competing builds (`sky-baseline-machine-2026-11-30.json`).
- **Flaky test check (`agent_runtime::m4_context_tests::adaptive_on_expands_structurally_when_embedding_provider_is_unavailable`):** Code inspection (`crates/ikore-core/src/agent_runtime.rs:3031–3098`) confirms the test inherits the default `DynamicContextPolicy::timeout_ms = 1,500` ms (`..Default::default()`) with `max_context_files = 1` and `AdaptiveContextMode::On` (`max_k = 2`). If its three sequential refreshes exceed 1,500 ms under host contention, `retrieve_context_candidates` stops on `timeout` and falls back to the legacy 1-file limit — producing the exact `1` vs. `3` documents assertion seen in the first `cargo test-all` run. Empirically (without modifying the test), the compiled test passed **5/5** isolated (116.5–129.0 ms), **12/12** under 6 concurrent `m4_context_tests` workers (137.7–207.4 ms), **15/15** under 4 concurrent full `ikore_core` test-suite processes (113.2–136.8 ms), and passed both `cargo test --locked -p ikore-core --lib` and `cargo test-all`. Reproducing the earlier failure therefore requires an unusually severe >1.5 s I/O stall rather than ordinary parallel test execution.
- **Observation (no production change):** Avoiding full-workspace re-reads on warm `VaultIndexCache` hits would prevent the legacy 1,500 ms timeout at `N ≤ 100`, but the legacy RAG is scheduled for removal in slice 4i and production code in `crates/ikore-core` was left untouched.

## Off-default ablations

The default `shadow` configuration above remains the **product baseline**. To measure the Section 2.4 native-versus-question ablation when legacy vector reranking actually runs, phase `retrieval-ablation` drove the real worker and deterministic provider boundary with `AdaptiveContextMode::Off` and all other product defaults unchanged (including the 1,500 ms deadline, `max_context_files = 4`, and labelled feature/stage seeds), using 1 discarded warmup and 5 counterbalanced repetitions per question.

- **Conditional `shadow-5s` rule:** Condition 2 (`shadow` with `dynamic_context_policy.timeout_ms = 5000`, the maximum accepted by `sanitized()`) was configured to run only if `off` delivered vectors on fewer than 95% of samples in either query mode. Because `off` delivered **420/420 (100.00%)** vector samples (`yaml_graph_rag`) in both Native and Question modes with zero fallbacks, `shadow-5s` was skipped per rule.
- **Native versus Question with vectors active:** With 100% vector reranking, Native achieved higher Recall@10 (**60.65%** vs. **56.94%**) and Recall@all (**87.50%** vs. **84.72%**) than Question (both well above the `shadow` graph-fallback baseline of 55.09% / 73.80%–72.69%), while Question achieved slightly higher context precision (**3.70%** vs. **3.59%**), higher file hit (**86.11%** vs. **83.33%**), higher cross-feature Recall@all (**41.67%** vs. **33.33%**), and lower similarity on unanswered questions (mean maximum **0.610** vs. **0.704**). Latency dropped by ~4.3× from ~1,931–1,943 ms to **448.0 / 518.0 ms** (Native) and **429.0 / 494.0 ms** (Question).

### Off-default ablation versus product shadow baseline

| Metric | Shadow baseline · Native | Shadow baseline · Question | Off ablation · Native | Off ablation · Question |
| --- | --- | --- | --- | --- |
| Vector share | 5/420 (1.19%) | 4/420 (0.95%) | 420/420 (100.00%) | 420/420 (100.00%) |
| Recall@5 *(not comparable without caveat)* | 1.39% | 1.39% | 1.39% | 1.39% |
| Recall@10 | 55.09% | 55.09% | 60.65% | 56.94% |
| Recall@all | 73.80% | 72.69% | 87.50% | 84.72% |
| Context precision | 2.86% | 2.82% | 3.59% | 3.70% |
| MRR *(not comparable without caveat)* | 0.116 | 0.116 | 0.136 | 0.129 |
| nDCG@10 *(not comparable without caveat)* | 0.206 | 0.206 | 0.219 | 0.208 |
| Tokens | 1,560.836 | 1,561.855 | 1,287.881 | 1,265.190 |
| Tokens per relevant hit | 1,428.040 | 1,432.289 | 1,307.282 | 1,255.169 |
| File hit | 88.89% | 88.89% | 83.33% | 86.11% |
| Line hit | 0.00% | 0.00% | 0.00% | 0.00% |
| Correct refusal | 0.00% | 0.00% | 0.00% | 0.00% |
| Tokens on unanswered questions | 1,569.667 | 1,569.667 | 1,170.750 | 1,222.083 |
| Mean maximum unanswered similarity | — | — | 0.704 | 0.610 |
| Maximum unanswered similarity | — | — | 0.748 | 0.730 |
| Latency p50 / p95 (ms) | 1,931.0 / 2,052.0 | 1,943.0 / 2,116.0 | 448.0 / 518.0 | 429.0 / 494.0 |
| Peak MiB (phase process) | 102.08 | 102.08 | 72.47 | 72.47 |

### Strategy breakdown (shadow baseline versus off ablation)

| Condition | Mode | Strategy | Samples | Share | R@10 | R@all | Precision | p50 / p95 ms | Fallbacks |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Shadow baseline | Native | aggregate | 420 | 100.00% | 55.09% | 73.80% | 2.86% | 1,931.0 / 2,052.0 | — |
| Shadow baseline | Native | yaml_graph | 415 | 98.81% | 55.59% | 73.43% | 2.85% | 1,932.0 / 2,073.0 | timeout 415 |
| Shadow baseline | Native | yaml_graph_rag | 5 | 1.19% | 20.00% | 100.00% | 3.90% | 1,173.0 / 1,339.0 | — |
| Shadow baseline | Question | aggregate | 420 | 100.00% | 55.09% | 72.69% | 2.82% | 1,943.0 / 2,116.0 | — |
| Shadow baseline | Question | yaml_graph | 416 | 99.05% | 55.43% | 73.22% | 2.84% | 1,943.0 / 2,117.0 | timeout 416 |
| Shadow baseline | Question | yaml_graph_rag | 4 | 0.95% | 25.00% | 25.00% | 0.73% | 1,164.0 / 1,285.0 | — |
| Off ablation | Native | aggregate | 420 | 100.00% | 60.65% | 87.50% | 3.59% | 448.0 / 518.0 | — |
| Off ablation | Native | yaml_graph | 0 | 0.00% | — | — | — | — / — | — |
| Off ablation | Native | yaml_graph_rag | 420 | 100.00% | 60.65% | 87.50% | 3.59% | 448.0 / 518.0 | — |
| Off ablation | Question | aggregate | 420 | 100.00% | 56.94% | 84.72% | 3.70% | 429.0 / 494.0 | — |
| Off ablation | Question | yaml_graph | 0 | 0.00% | — | — | — | — / — | — |
| Off ablation | Question | yaml_graph_rag | 420 | 100.00% | 56.94% | 84.72% | 3.70% | 429.0 / 494.0 | — |

### Reference subsets under `off` (off-default ablation)

| Mode | Subset | Samples | Vector share | R@5* | R@10 | R@all | MRR* | Precision | p50 / p95 ms |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Native | Confusable targets | 95 | 95/95 (100.00%) | 5.26% | 64.91% | 64.91% | 0.202 | 3.88% | 452.0 / 514.0 |
| Native | Across features | 60 | 60/60 (100.00%) | 0.00% | 30.56% | 33.33% | 0.146 | 3.89% | 440.0 / 504.0 |
| Native | No feature hint | 120 | 120/120 (100.00%) | 4.17% | 70.83% | 100.00% | 0.163 | 4.73% | 455.0 / 523.0 |
| Question | Confusable targets | 95 | 95/95 (100.00%) | 5.26% | 61.40% | 70.18% | 0.194 | 5.17% | 436.0 / 508.0 |
| Question | Across features | 60 | 60/60 (100.00%) | 0.00% | 33.33% | 41.67% | 0.138 | 5.49% | 437.0 / 485.0 |
| Question | No feature hint | 120 | 120/120 (100.00%) | 4.17% | 66.67% | 95.83% | 0.153 | 4.43% | 429.0 / 508.0 |

*`R@5*` and `MRR*` are not directly comparable with Sky without caveat (see Rank metrics caveat below).*

### Scale under `off` (`N = 100` and `N = 1,000`)

| N | Mode | Shadow vector share | Shadow p50 / p95 ms | Shadow Peak MiB | Off vector share | Off p50 / p95 ms | Off Peak MiB | Off fallbacks |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | Native | 0/15 (0.00%) | 1,602.0 / 1,764.0 | 29.43 | 15/15 (100.00%) | 452.0 / 535.0 | 29.34 | — |
| 100 | Question | 0/15 (0.00%) | 1,615.0 / 2,220.0 | 29.43 | 15/15 (100.00%) | 419.0 / 488.0 | 29.34 | — |
| 1000 | Native | 0/15 (0.00%) | 7,020.0 / 7,573.0 | 47.63 | 0/15 (0.00%) | 3,942.0 / 4,808.0 | 37.14 | timeout 15 |
| 1000 | Question | 0/15 (0.00%) | 7,058.0 / 7,202.0 | 47.63 | 0/15 (0.00%) | 3,992.0 / 4,174.0 | 37.14 | timeout 15 |

- At `N = 100`, removing the three extra shadow refreshes restored vector usage from 0/15 to **15/15 (100.00%)** in both modes (p50 **452.0 ms** Native, **419.0 ms** Question; index time 55.61 s, SQLite 3.61 MiB).
- At `N = 1,000`, even a single refresh exceeded the 1,500 ms deadline (`3,770.94 ms` isolated in Part A; `3,942.0 ms` Native / `3,992.0 ms` Question in `scale-1000-off`; index time 573.14 s, SQLite 13.89 MiB), yielding **0/15 (0.00%)** vector samples (15/15 `timeout` in both modes).
- **`N = 10,000` was not run under `off`:** Part A directly measured a single warm `get_context_candidates` refresh at `N = 10,000` as **276,205.64 ms** p50 (p95 **281,960.19 ms**), roughly **184×** the 1,500 ms deadline. Because `off` still executes that single refresh before invoking Ollama, it is structurally guaranteed to produce 0/15 vector samples and ~4+ minutes per query.

Raw outputs for Parts A, B, and C, the flaky-test runs, and the 10 validation gates are preserved in [sky-baseline-layer2-ablation-2026-11-30.json](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-baseline-layer2-ablation-2026-11-30.json).

### Second-correction validation gates (10/10 passed)

| Command | Exit | Seconds |
| --- | --- | --- |
| cargo fmt --all -- --check | 0 | 8.2 |
| cargo clippy --workspace --all-targets --locked -- -D warnings | 0 | 84.9 |
| cargo clippy -p ikore-core --features bench-hooks --all-targets --locked -- -D warnings | 0 | 2.8 |
| cargo clippy -p ikore-test-support --features sky-baseline --all-targets --locked -- -D warnings | 0 | 0.8 |
| cargo test --locked -p ikore-test-support --lib sky_bench -- --test-threads=2 | 0 | 7.3 |
| cargo test --locked -p ikore-test-support --features sky-baseline --lib sky_bench -- --test-threads=2 | 0 | 6.0 |
| cargo test --locked -p ikore-core --features bench-hooks --lib benchmark_query_is_scoped_to_the_wrapped_stage | 0 | 1.6 |
| cargo test-support | 0 | 2,354.3 |
| cargo test --locked -p ikore-core --lib | 0 | 2,893.9 |
| cargo test-all | 0 | 4,685.3 |

## Rank metrics caveat

**Legacy `Recall@5`, `MRR`, and `nDCG@10` are not directly comparable with Sky without caveat.** The legacy system delivers whole feature notes pinned first, so fact positions 1–5 are fixed by the renderer's note layout rather than ranked per fact, whereas Sky ranks individual Stars directly; by construction, rank-sensitive metrics favor Sky. `Recall@10`, `Recall@all`, context precision, tokens, file/line hit, and correct refusal remain valid comparison metrics.

- **Corpus coverage:** The 72 answerable questions require **61 distinct facts** out of **298** (**20.47%**) across **96** requirement slots.
- **Kind skew:** `flow` (30/96 = 31.25%) and `data-model` (28/96 = 29.17%) account for **58/96 (60.42%)** of all requirement slots even though those two kinds represent only **24/298 (8.05%)** of the corpus (every single `flow` and `data-model` fact is required, whereas `config`, `decision`, `glossary`, `gotcha`, and `invariant` have zero requirements).
- **Fact reuse:** The most reused fact is **`F0041`** (**6 questions**), followed by `F0184` (5), `F0256` (4), and `F0040` (4).
- **Layout lock-in in positions 1–5:** Across **all four** `(condition, mode)` combinations — including `off` with 100% vector reranking — positions 1–5 are occupied exclusively by the same **60 distinct opening facts** (the first five facts of the 12 feature notes). Only **1 of the 61** required facts (`F0001`, asked in `Q001`, 5/480 slots) falls in positions 1–5, capping `Recall@5` at **1.39%** regardless of whether vectors run, while the majority of first relevant hits land at positions **6–8** (210/360 = **58.33%** in both shadow modes; 235/360 = **65.28%** in `off` Native; 225/360 = **62.50%** in `off` Question).

### Requirement distribution by fact kind

| Kind | Corpus facts (n=298) | Corpus share | Distinct required (n=61) | Requirement slots (n=96) | Requirement share |
| --- | --- | --- | --- | --- | --- |
| behavior | 80 | 26.85% | 13 | 14 | 14.58% |
| config | 12 | 4.03% | 0 | 0 | 0.00% |
| contract | 60 | 20.13% | 12 | 12 | 12.50% |
| data-model | 12 | 4.03% | 12 | 28 | 29.17% |
| decision | 24 | 8.05% | 0 | 0 | 0.00% |
| flow | 12 | 4.03% | 12 | 30 | 31.25% |
| glossary | 12 | 4.03% | 0 | 0 | 0.00% |
| gotcha | 12 | 4.03% | 0 | 0 | 0.00% |
| invariant | 1 | 0.34% | 0 | 0 | 0.00% |
| test | 73 | 24.50% | 12 | 12 | 12.50% |

### Required facts in top 5 and first-relevant-fact position (n = 360 answerable samples)

| Condition & mode | Distinct facts in pos 1–5 | Required facts in pos 1–5 | Required slots in pos 1–5 | First hit @1 | First hit @6–8 | First hit @9–10 | First hit @11+ | Not delivered |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Shadow baseline · Native | 60 | 1/61 (F0001) | 5/480 | 5 (1.39%) | 210 (58.33%) | 5 (1.39%) | 69 (19.17%) | 71 (19.72%) |
| Shadow baseline · Question | 60 | 1/61 (F0001) | 5/480 | 5 (1.39%) | 210 (58.33%) | 5 (1.39%) | 65 (18.06%) | 75 (20.83%) |
| Off ablation · Native | 60 | 1/61 (F0001) | 5/480 | 5 (1.39%) | 235 (65.28%) | 15 (4.17%) | 100 (27.78%) | 5 (1.39%) |
| Off ablation · Question | 60 | 1/61 (F0001) | 5/480 | 5 (1.39%) | 225 (62.50%) | 10 (2.78%) | 100 (27.78%) | 20 (5.56%) |

Full first-relevant-fact rank counts across the 360 answerable samples:

- **Shadow Native:** #1: 5, #6: 105, #7: 55, #8: 50, #10: 5, #11: 15, #13: 10, #14: 15, #15: 9, #16: 5, #22: 10, #23: 5, miss: 71
- **Shadow Question:** #1: 5, #6: 105, #7: 55, #8: 50, #10: 5, #11: 15, #13: 10, #14: 15, #15: 5, #16: 5, #22: 10, #23: 5, miss: 75
- **Off Native:** #1: 5, #6: 105, #7: 65, #8: 65, #9: 5, #10: 10, #11: 25, #12: 25, #13: 10, #15: 25, #16: 5, #20: 10, miss: 5
- **Off Question:** #1: 5, #6: 105, #7: 25, #8: 95, #9: 10, #12: 40, #13: 15, #14: 20, #15: 5, #17: 5, #18: 5, #19: 10, miss: 20

Option analysis for handling this in Layer 5 (including the verified list of phases that read `questions.yaml`: `retrieval`, `retrieval-ablation`, `e7`, and the `retrieval` checkout of `legacy-graph-cost`) is recorded under open question **2-Q7** in the Layer 2 plan record.

## Rebalanced question set (v2)

Following decision **2-Q7 (option b)**, `crates/ikore-test-support/fixtures/sky-bench/questions.yaml` was rewritten over the unchanged frozen parcel clearinghouse corpus (`facts.yaml`, `mock-repo/`, `mutations.yaml`, `pulsations.yaml`, `s15-scenario.yaml`, and `scale.yaml` are byte-identical) and frozen in data-only commit `fafc109` (`fafc109400b436277e9a6fbc10daf294ca2111a3`) before any measurement. The v1 question set (`c73f27de…`) remains historical in the earlier sections; **the Layer 5 comparison uses v2**.

- **How v2 was generated:** All **144** questions (`V2-Q001`–`V2-Q144`: **120** answerable and **24** unanswered, preserving the 5:1 ratio, 12 questions per feature across all 7 categories) were **hand-authored** in natural English against `facts.yaml` and verified by deterministic Rust self-checks in `crates/ikore-test-support/src/sky_bench/tests/diversity.rs` (commit `63a596e`). All **144/144** grammatical skeletons are unique (maximum frequency **1** vs. limit `≤ 2`), **87/144 (60.42%)** have `max_target_jaccard < 0.2` (maximum `0.355`, zero 5-word contiguous copies), and zero questions copy from v1 (maximum Jaccard against any v1 question is `0.280` between `V2-Q022` and `Q019`). Reference subsets preserve v1 proportions: **40/120 (33.33%)** without a feature hint (`names_feature: false`), **20/120 (16.67%)** cross-feature, and **31/120 (25.83%)** with a confusable target.
- **Manifest v2 alongside v1:** Manifest v1 is `c73f27de75a24a22c2b43f5dfcc0bdda95bbd1d1c44688c36774328bf4c5a4c8` (freeze `f79baee`); **manifest v2 is `7ccba89affa6cf5a5e8d3c7e6985c88e710c0b2c413a37b15bb5b0c2682f35ca`** (freeze `fafc109`). Only the single `questions.yaml` line changed; all other **82** lines of `MANIFEST.sha256` are byte-identical:

```diff
diff --git a/crates/ikore-test-support/fixtures/sky-bench/MANIFEST.sha256 b/crates/ikore-test-support/fixtures/sky-bench/MANIFEST.sha256
index af50518..13b20c9 100644
--- a/crates/ikore-test-support/fixtures/sky-bench/MANIFEST.sha256
+++ b/crates/ikore-test-support/fixtures/sky-bench/MANIFEST.sha256
@@ -78,6 +78,6 @@ a510ce750ef8ecf31d05e24a38f361d1b40d7030624cef81cba05493b6103887  mock-repo/ui/d
 7c814df52fbcdc3b52bdf1d82d0b040ec6fefd477629fbf249b3623cc7d06784  mock-repo/ui/packing.tsx
 6a4cc9f97bbe9e0e21e3e3b8ea28de39439cc553e33a8b841dd05e23f6415e49  mutations.yaml
 1d2b4e028a175d774c3e29b6d17584c957048782d76a2c5b62a947e70bbc8536  pulsations.yaml
-4ea4b02c386a1e8b6cda7acc50eebad54f9554d8e4cb3b750137abd10e18ec1b  questions.yaml
+067542dc44086810731a9c49f853d2118a9eb61d26ffbad8d0c45bcc8156cbc6  questions.yaml
 c14864c228e9c962caab05734203f1be09fe1d4c18ba79e013f92d0c7f9183d7  s15-scenario.yaml
 772743e3076c5e96686bb0549e74892a0da5d2d84b837f9f68e2715b64c7fec4  scale.yaml
```

- **Phases re-run versus kept unchanged:** Only the three phases that read `questions.yaml` and depend on its content were re-run in release LTO (`e7`, `retrieval-ablation`, and `retrieval`; all three completed on continuous AC power with sleep inhibited, zero Windows suspend/resume events, zero competing builds, and zero discarded attempts). **`legacy-graph-cost` was not re-run** because the question only selects feature and stage for the graph request and vault refresh / graph traversal cost does not depend on the question text or target balance. `scale-100`, `scale-1000`, `scale-10000`, `scale-100-off`, `scale-1000-off`, `sqlite`, `mutations`, and `pulsations` do not read `questions.yaml` and remain unchanged.

### Coverage and balance comparison (v1 versus v2)

v2 expands coverage from **61/298 (20.47%)** to **189/298 (63.42%)** distinct facts across **192** requirement slots, lowering maximum fact reuse from **6** (`F0041`) to **2** (`F0178`, `F0241`, `F0244`). Every multi-fact kind sits within **±1.55 pp** of its corpus share (vs. the ±5.00 pp limit) with at least **7** slots (vs. ≥ 4), `invariant` (`F0298`) appears **1** time (within 1–3), and opening-position facts (positions 1–5 of `features/*.md`, 60/298 = 20.13%) rise from **1/96 (1.04%)** to **38/192 (19.79%, −0.34 pp)**.

| Fact kind / stratum | Corpus facts (n=298) | Corpus share | v1 distinct (n=61) | v1 slots (n=96) | v1 share | v2 distinct (n=189) | v2 slots (n=192) | v2 share | v2 delta vs corpus |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| behavior | 80 | 26.85% | 13 | 14 | 14.58% | 49 | 52 | 27.08% | +0.24 pp |
| config | 12 | 4.03% | 0 | 0 | 0.00% | 7 | 7 | 3.65% | -0.38 pp |
| contract | 60 | 20.13% | 12 | 12 | 12.50% | 40 | 40 | 20.83% | +0.70 pp |
| data-model | 12 | 4.03% | 12 | 28 | 29.17% | 7 | 7 | 3.65% | -0.38 pp |
| decision | 24 | 8.05% | 0 | 0 | 0.00% | 14 | 14 | 7.29% | -0.76 pp |
| flow | 12 | 4.03% | 12 | 30 | 31.25% | 7 | 7 | 3.65% | -0.38 pp |
| glossary | 12 | 4.03% | 0 | 0 | 0.00% | 7 | 7 | 3.65% | -0.38 pp |
| gotcha | 12 | 4.03% | 0 | 0 | 0.00% | 7 | 7 | 3.65% | -0.38 pp |
| invariant | 1 | 0.34% | 0 | 0 | 0.00% | 1 | 1 | 0.52% | +0.19 pp *(exempt)* |
| test | 73 | 24.50% | 12 | 12 | 12.50% | 50 | 50 | 26.04% | +1.55 pp |
| **Opening pos 1–5 (`features/*.md`)** | **60** | **20.13%** | **1** | **1** | **1.04%** | **35** | **38** | **19.79%** | **-0.34 pp** |

### Opening-position share and first-hit ranks per condition on v2 (n = 600 answerable samples, 960 evaluated requirement slots)

| Condition & mode | Distinct facts in pos 1–5 | Required facts in pos 1–5 | Required slots in pos 1–5 (share) | R@10 hits from opening | First hit @1–5 | First hit @6–8 | First hit @9–10 | First hit @11+ | Not delivered |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Shadow baseline · Native | 60 | 27/189 | 140/960 (14.58%) | 140/240 (58.33%) | 140 (23.33%) | 71 (11.83%) | 14 (2.33%) | 115 (19.17%) | 260 (43.33%) |
| Shadow baseline · Question | 60 | 27/189 | 140/960 (14.58%) | 140/240 (58.33%) | 140 (23.33%) | 70 (11.67%) | 15 (2.50%) | 115 (19.17%) | 260 (43.33%) |
| Off ablation · Native | 60 | 27/189 | 140/960 (14.58%) | 140/395 (35.44%) | 140 (23.33%) | 105 (17.50%) | 85 (14.17%) | 205 (34.17%) | 65 (10.83%) |
| Off ablation · Question | 60 | 27/189 | 140/960 (14.58%) | 140/575 (24.35%) | 140 (23.33%) | 240 (40.00%) | 90 (15.00%) | 100 (16.67%) | 30 (5.00%) |

Across all four `(condition, mode)` combinations on v2, positions 1–5 still contain the same **60** feature-note opening facts, now covering **27/189** distinct required facts (**140/960 = 14.58%** of evaluated slots, matching the 28 same-feature opening slots × 5 repetitions whose owning feature note is pinned first by the question's feature seed; the remaining 10 opening slots are second targets of cross-feature contrast questions whose owning feature note ranks below the seeded feature note). Per **D-L2-3**, `Recall@5`, `MRR`, and `nDCG@10` are **comparable with caveat only on v2** (because legacy whole-note layout still fixes ranks 1–5 inside the pinned feature note) and remain **not comparable on v1**.

### v2 retrieval: product shadow baseline versus `off` ablation

In `retrieval-ablation` on v2, `AdaptiveContextMode::Off` achieved **720/720 (100.00%)** vector samples (`yaml_graph_rag`) in both Native and Question modes, so `shadow-5s` was skipped under the 95% trigger rule. Under default `shadow`, **718/720 (99.72%)** Native and **719/720 (99.86%)** Question samples fell back to `yaml_graph` by timeout. In `adaptive_on` (Native, 720 samples), line hit was **7.92%** (`n = 505`) and context precision was **1.75%**.

| Metric | v2 Shadow · Native | v2 Shadow · Question | v2 Off · Native | v2 Off · Question |
| --- | ---: | ---: | ---: | ---: |
| Vector share | 2/720 (0.28%) | 1/720 (0.14%) | 720/720 (100.00%) | 720/720 (100.00%) |
| Recall@5 *(D-L2-3: comparable with caveat on v2)* | 13.06% | 13.06% | 13.06% | 13.06% |
| Recall@10 | 25.56% | 25.56% | 43.33% | 65.00% |
| Recall@all | 46.53% | 46.53% | 78.75% | 85.14% |
| Context precision | 2.09% | 2.09% | 4.07% | 4.09% |
| MRR *(D-L2-3: comparable with caveat on v2)* | 0.158 | 0.158 | 0.192 | 0.210 |
| nDCG@10 *(D-L2-3: comparable with caveat on v2)* | 0.141 | 0.141 | 0.200 | 0.277 |
| Tokens | 1,569.368 | 1,569.253 | 1,329.868 | 1,398.160 |
| Tokens per relevant hit | 1,416.556 | 1,417.189 | 1,136.089 | 1,206.316 |
| File hit *(n = 505 coded samples)* | 75.25% | 75.25% | 86.14% | 94.06% |
| Line hit *(n = 505 coded samples)* | 0.00% | 0.00% | 0.00% | 0.00% |
| Correct refusal *(n = 120 unanswered)* | 0.00% | 0.00% | 0.00% | 0.00% |
| Tokens on unanswered questions | 1,569.667 | 1,569.667 | 1,198.250 | 1,166.708 |
| Mean maximum unanswered similarity | — | — | 0.709 | 0.571 |
| Maximum unanswered similarity | — | — | 0.755 | 0.640 |
| Latency p50 / p95 (ms) | 1,697.0 / 1,916.0 | 1,698.0 / 1,936.0 | 603.0 / 692.0 | 577.0 / 672.0 |
| Peak MiB (phase process) | 136.81 | 136.81 | 104.89 | 104.89 |

### v2 strategy breakdown (`shadow` and `off`)

| Condition | Mode | Strategy | Samples | Share | R@5* | R@10 | R@all | Precision | p50 / p95 ms | Fallbacks |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Shadow baseline | Native | aggregate | 720 | 100.00% | 13.06% | 25.56% | 46.53% | 2.09% | 1,697.0 / 1,916.0 | — |
| Shadow baseline | Native | yaml_graph | 718 | 99.72% | 13.02% | 25.47% | 46.52% | 2.09% | 1,697.0 / 1,919.0 | timeout 718 |
| Shadow baseline | Native | yaml_graph_rag | 2 | 0.28% | 25.00% | 50.00% | 50.00% | 3.65% | 1,597.0 / 1,647.0 | — |
| Shadow baseline | Question | aggregate | 720 | 100.00% | 13.06% | 25.56% | 46.53% | 2.09% | 1,698.0 / 1,936.0 | — |
| Shadow baseline | Question | yaml_graph | 719 | 99.86% | 13.08% | 25.60% | 46.61% | 2.09% | 1,699.0 / 1,937.0 | timeout 719 |
| Shadow baseline | Question | yaml_graph_rag | 1 | 0.14% | 0.00% | 0.00% | 0.00% | 0.00% | 1,609.0 / 1,609.0 | — |
| Off ablation | Native | aggregate | 720 | 100.00% | 13.06% | 43.33% | 78.75% | 4.07% | 603.0 / 692.0 | — |
| Off ablation | Native | yaml_graph | 0 | 0.00% | — | — | — | — | — / — | — |
| Off ablation | Native | yaml_graph_rag | 720 | 100.00% | 13.06% | 43.33% | 78.75% | 4.07% | 603.0 / 692.0 | — |
| Off ablation | Question | aggregate | 720 | 100.00% | 13.06% | 65.00% | 85.14% | 4.09% | 577.0 / 672.0 | — |
| Off ablation | Question | yaml_graph | 0 | 0.00% | — | — | — | — | — / — | — |
| Off ablation | Question | yaml_graph_rag | 720 | 100.00% | 13.06% | 65.00% | 85.14% | 4.09% | 577.0 / 672.0 | — |

### v2 reference subsets (`shadow` and `off`)

| Condition | Mode | Subset | Samples | Vector share | R@5* | R@10 | R@all | MRR* | nDCG@10* | Precision | p50 / p95 ms |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Shadow baseline | Native | Confusable targets | 155 | 2/155 (1.29%) | 46.24% | 60.22% | 67.74% | 0.415 | 0.384 | 4.04% | 1,691.0 / 1,889.0 |
| Shadow baseline | Native | Across features | 100 | 2/100 (2.00%) | 25.00% | 40.00% | 47.50% | 0.265 | 0.235 | 2.94% | 1,686.0 / 1,813.0 |
| Shadow baseline | Native | No feature hint | 200 | 1/200 (0.50%) | 27.50% | 32.50% | 40.00% | 0.204 | 0.205 | 1.70% | 1,691.0 / 1,910.0 |
| Shadow baseline | Question | Confusable targets | 155 | 0/155 (0.00%) | 46.24% | 60.22% | 67.74% | 0.415 | 0.383 | 4.03% | 1,707.0 / 1,938.0 |
| Shadow baseline | Question | Across features | 100 | 0/100 (0.00%) | 25.00% | 40.00% | 47.50% | 0.264 | 0.235 | 2.93% | 1,708.0 / 1,866.0 |
| Shadow baseline | Question | No feature hint | 200 | 1/200 (0.50%) | 27.50% | 32.50% | 40.00% | 0.204 | 0.205 | 1.70% | 1,694.0 / 1,937.0 |
| Off ablation | Native | Confusable targets | 155 | 155/155 (100.00%) | 46.24% | 64.52% | 68.82% | 0.416 | 0.403 | 5.00% | 594.0 / 692.0 |
| Off ablation | Native | Across features | 100 | 100/100 (100.00%) | 25.00% | 40.00% | 47.50% | 0.265 | 0.236 | 3.58% | 598.0 / 689.0 |
| Off ablation | Native | No feature hint | 200 | 200/200 (100.00%) | 27.50% | 41.25% | 72.50% | 0.234 | 0.234 | 3.89% | 601.0 / 690.0 |
| Off ablation | Question | Confusable targets | 155 | 155/155 (100.00%) | 46.24% | 65.59% | 73.12% | 0.414 | 0.406 | 5.02% | 585.0 / 668.0 |
| Off ablation | Question | Across features | 100 | 100/100 (100.00%) | 25.00% | 40.00% | 50.00% | 0.269 | 0.235 | 3.78% | 588.0 / 665.0 |
| Off ablation | Question | No feature hint | 200 | 200/200 (100.00%) | 27.50% | 66.25% | 80.00% | 0.259 | 0.323 | 3.90% | 572.0 / 668.0 |

*Per **D-L2-3**, `R@5*`, `MRR*`, and `nDCG@10*` are comparable with caveat on v2 only (the legacy whole-note layout caveat still applies) and remain not comparable on v1.*

### Side-by-side comparison: v1 versus v2

| Condition & mode | v1 Vec % | v1 R@5† | v1 R@10 | v1 R@all | v1 MRR† | v1 nDCG@10† | v1 p50 ms | v2 Vec % | v2 R@5* | v2 R@10 | v2 R@all | v2 MRR* | v2 nDCG@10* | v2 p50 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Shadow · Native | 1.19% | 1.39% | 55.09% | 73.80% | 0.116 | 0.206 | 1,931.0 | 0.28% | 13.06% | 25.56% | 46.53% | 0.158 | 0.141 | 1,697.0 |
| Shadow · Question | 0.95% | 1.39% | 55.09% | 72.69% | 0.116 | 0.206 | 1,943.0 | 0.14% | 13.06% | 25.56% | 46.53% | 0.158 | 0.141 | 1,698.0 |
| Off · Native | 100.00% | 1.39% | 60.65% | 87.50% | 0.136 | 0.219 | 448.0 | 100.00% | 13.06% | 43.33% | 78.75% | 0.192 | 0.200 | 603.0 |
| Off · Question | 100.00% | 1.39% | 56.94% | 84.72% | 0.129 | 0.208 | 429.0 | 100.00% | 13.06% | 65.00% | 85.14% | 0.210 | 0.277 | 577.0 |

†v1 rank metrics (`R@5`, `MRR`, `nDCG@10`) are **not comparable** with Sky (D-L2-3). *v2 rank metrics are **comparable with caveat** (D-L2-3). Rebalancing exposes two effects hidden by v1's 60.42% `flow`+`data-model` skew: (1) default `shadow` graph fallback drops from 55.09% to **25.56%** Recall@10 (46.53% Recall@all) once questions span all 10 fact kinds, and (2) with 100% vector reranking under `off`, querying with the actual **Question** outperforms the generic **Native** seed by **+21.67 pp** in Recall@10 (**65.00%** vs. **43.33%**, and **+25.00 pp** on unnamed questions: **66.25%** vs. **41.25%**), establishing **`off` Question** as the strongest legacy quality baseline under **D-L2-2**.

### E7 on v2 (`n = 144` questions, `2,000` stars)

Across all 144 v2 questions and 2,000 synthetic stars with the ratified prefixes `search_query: ` and `search_document: ` (2-Q2), batch-vs-individual equivalence passed at batch sizes 15 and 32 with minimum cosine **0.9999999999999998** (model digest `0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f`). Measured p50 latencies (5 rounds after 1 discarded warmup): `warm` **67.2 ms**, `cold` **375.9 ms**, `batch_15` **871.8 ms**, `parallel_15` **914.6 ms**, `reindex_16` **4,896.4 ms**, and `reindex_32` **4,834.3 ms**.

Raw v2 outputs, per-condition opening-fact audits, coverage checks, and validation gate results are preserved in [sky-baseline-layer2-questions-v2-2026-12-01.json](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-baseline-layer2-questions-v2-2026-12-01.json). Under decision 2-Q7, **the Layer 5 comparison uses v2**.

### Third-correction validation gates (10/10 passed on `63a596e`)

| Command | Exit | Seconds |
| --- | ---: | ---: |
| cargo fmt --all -- --check | 0 | 9.3 |
| cargo clippy --workspace --all-targets --locked -- -D warnings | 0 | 4.9 |
| cargo clippy -p ikore-core --features bench-hooks --all-targets --locked -- -D warnings | 0 | 2.4 |
| cargo clippy -p ikore-test-support --features sky-baseline --all-targets --locked -- -D warnings | 0 | 2.1 |
| cargo test --locked -p ikore-test-support --lib sky_bench -- --test-threads=2 | 0 | 6.6 |
| cargo test --locked -p ikore-test-support --features sky-baseline --lib sky_bench -- --test-threads=2 | 0 | 7.1 |
| cargo test --locked -p ikore-core --features bench-hooks --lib benchmark_query_is_scoped_to_the_wrapped_stage | 0 | 0.8 |
| cargo test-support | 0 | 2,240.6 |
| cargo test --locked -p ikore-core --lib | 0 | 2,543.7 |
| cargo test-all | 0 | 3,721.7 |

Both `sky_bench` generator/self-check suites (including `rebalanced_v2_question_set_satisfies_coverage_and_balance_invariants`) finished well below the 30 s budget (**6.6 s** and **7.1 s**). Earlier gate attempts encountered three transient host-contention failures in untouched crates (neither `crates/ikore-ui` nor `crates/ikore-core` was modified from `main`), all recorded in the raw JSON: (1) `ikore-ui` `settings::tests::automatic_selection_hydrates_forms_and_refresh_preserves_same_selection_drafts` (`crates/ikore-ui/src/settings.rs:2077`, 1 s poll expired under parallel UI load; passed isolated in 3.44 s and in the clean `cargo test-support` rerun); (2) `ikore-core` `qualified_cargo_executes_a_real_offline_workspace_and_rejects_missing_preparation` (`runner.rs:1208`) and `host_tool_commit_and_push_pipeline_runs_in_automation_lane_and_links_git_operation` (`custom_pipelines/tests.rs:1367`) under default unconstrained thread parallelism (passed isolated in 9.06 s and 19.92 s); and (3) `ikore-core` `git_tool::tests::commit_plan_groups_tasks_merges_shared_file_preserves_dirty_worktree_and_builds_report` (`git_tool/tests.rs:595`, Windows `ResumeThread returned suspend count 2, expected 1` under unconstrained threads; passed isolated in 22.08 s). Every one of the 10 exact commands then passed with exit code `0` on commit `63a596e` (including `cargo test --locked -p ikore-core --lib`: 1,329 passed, 0 failed, 8 ignored; and `cargo test-all`: full workspace and doctests green).
