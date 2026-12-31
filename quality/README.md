# Quality evidence

This directory contains dated implementation reports, benchmarks, threat models
and planning documents. A plan is not an implementation report. A passing
historical check applies to the source and environment identified in that report.

## Retention

Keep Markdown summaries, `distribution-policy.json`, `f28-open-items.md` and
all inputs used by code, scripts or tests. Keep new supporting evidence below
100 KB per file. Referenced inputs take precedence over the size budget.
Store raw runs, diagnostic builds and temporary harnesses outside Git.
Use an ignored output directory when generating new measurements.

The 2026-12-31 cleanup preserved the original files in the local archive
`target/archived-quality-2026-12.zip` with repository-relative names.
The original host queue report is also in that archive. Its tracked copy
differs only in JSON whitespace. Historical links to archived files use
the last full tree. For older commands that name raw files, retrieve them
from revision `6f474c42a29441641abeb63ad987e34711a117f4` in an isolated
directory before replay. The local archive is disposable build output.

## Starting points

| Topic | Public reference |
|---|---|
| Feature 28 Layer 4, closing Stage 7 and release latency (2026-12-29) | [Stage 7 gate (10/10), all 19 ADR-039 release scenarios, 4F at-rest proof, 4G choices and isolated SQLite write, and 12E distribution limits](f28-camada-4-closing-2026-12-29.md) |
| Feature 28, to revisit at the end | [Caveats left open until the implementation ends](f28-open-items.md) |
| Redaction of the execution timeline | [Quoted values kept by the redaction of the timeline, the fix and the repair of older rows](timeline-redaction-2026-12-24.md) |
| Redaction of the audit tables | [Permission refusals, CLI subagent runs and agent summaries kept unredacted, the fix and the repair of older rows](audit-tables-redaction-2026-12-24.md) |
| Feature 28 Sublayer 4G, third finish and acceptance (12I) | [Joint visual review across all Layer 4 screens, keyboard focus, real-database persistence, read-only diff review, and clean paired latency](f28-4g-acceptance-2026-12-29.md) |
| Feature 28 Sublayer 4G, technical views (12H) | [Workspace, Diff, editor, Logs, terminal, clean-context review fixes, and paired latency](f28-4g-technical-validation-2026-12-28.md) |
| Feature 28 Sublayer 4G, shell and reading surfaces (12G) | [Shared shell, `HVC-GPUI-011`, reading surfaces, visual QA, and paired latency](f28-4g-reading-validation-2026-12-27.md) |
| Feature 28 Sublayer 4G, profiles in Settings | [Six profiles tried on a sample and applied, saving before showing, reopening, and latency](f28-4g-settings-validation-2026-12-26.md) |
| Feature 28 Sublayer 4G, typefaces | [Twelve embedded families, their origin and license, what Windows serves, cost and latency](f28-4g-fonts-validation-2026-12-26.md) |
| Feature 28 Sublayer 4F | [Live icons on the rail, the plan quota as rings, `get_usage` as the first source of Claude, and latency](f28-4f-validation-2026-12-26.md) |
| Feature 28 Layer 4 finishing pass 2 | [Workspace and Notes against the v4 prototype, the review of 4D6 and latency before and after](f28-acabamento-2-validation-2026-12-26.md) |
| Feature 28 Sublayer 4D6 | [Notes: the wall of every project, the note page with Undo, Review new, the way to the Forge and latency with 170 notes](f28-4d6-validation-2026-12-25.md) |
| Feature 28 Sublayer 4D4 | [The Workspace: the reading room, a reader per type, live agents, the review of 4D1 and latency with 12,000 files](f28-4d4-validation-2026-12-25.md) |
| Feature 28 Sublayer 4D1 | [The Observatory: the Sky, the load of a project, the review of 4D3 and latency with 10,000 notes](f28-4d1-validation-2026-12-24.md) |
| Feature 28 Layer 4 finishing pass 1 | [Companion, Settings and Logs against the v4 prototype, the keyboard after a click and latency](f28-acabamento-1-validation-2026-12-24.md) |
| Feature 28 Sublayer 4D3 | [The Logs: explorer, a run with its tape, blocks, replay and terminal, the review of 4D5b and latency](f28-4d3-validation-2026-12-24.md) |
| Feature 28 Sublayer 4D5b | [The Forge, the journey of a feature, deliberate breaks of a rule, the review of 4D5a and latency](f28-4d5b-validation-2026-12-24.md) |
| Feature 28 Sublayer 4D5a | [The Home of every project, its zoom to the other screens, the review of 4D2 and latency](f28-4d5a-validation-2026-12-23.md) |
| Feature 28 Sublayer 4E | [The Companion over every project, the floating chat, Settings, the reserve and latency](f28-4e-validation-2026-12-23.md) |
| Feature 28 Sublayer 4D2 | [Pulsations as lanes, map, trace, replay and grid, the review of 4E and latency](f28-4d2-validation-2026-12-23.md) |
| Feature 28 Sublayer 4C | [What needs you, the review by line, sounds, `ComponentTreeV1` and latency](f28-4c-validation-2026-12-22.md) |
| Feature 28 Sublayers 4A and 4B, finish | [Review, corrections, visual finish and latency of the shell and the Pipelines screen](f28-4a-4b-finish-2026-12-22.md) |
| Feature 28 Sublayer 4B | [Unified Pipelines screen, N303 thumbnails, Instructions editor + Skills Chest, F28-Q56/Q58, Visual QA, and ADR-039 scale validation](f28-4b-validation-2026-12-21.md) |
| Feature 28 Sublayer 4A | [Common shell, themes, motion engine, unified icons, visual QA, and ADR-039 validation](f28-4a-validation-2026-12-21.md) |
| Feature 28 Sublayer 3C | [Durable pipeline checkpoints, line notes, reminders and the Visualizer](f28-3c-checkpoints-2026-12-17.md) |
| Feature 28 Sublayer 3D | [Schedules, action nodes, linked pipelines and the Sky matrix](f28-3d-schedules-actions-and-linked-pipelines-2026-12-18.md) |
| Feature 28 Sublayer 3E | [Default pipelines outside the pulsation and the Feature 27 template swap](f28-3e-default-pipelines-2026-12-18.md) |
| Feature 28 Sublayer 3G, cut 1 | [The charge of the whole project, layers 1 and 2](f28-3g-r1-project-charge-2026-12-18.md) |
| Feature 28 Sublayer 3G, cut 2 | [Module summaries, the architecture portrait and its proposals](f28-3g-r2-architecture-portrait-2026-12-18.md) |
| Feature 28 Sublayer 3G, cut 3 | [The architecture rule engine and the decisive proof of 3G](f28-3g-r3-rule-engine-2026-12-18.md) |
| Feature 28 layer 3, measurements | [Every role on one light profile: the charge, the portrait, fit marks and the Forge comparison](f28-3-haiku-medium-2026-12-22.md) |
| Feature 28 Sublayer 3F, cut 1 | ["Create feature" as one pipeline execution, host verdicts, recovery, and measurement protocol](f28-3f-create-feature-r1-2026-12-19.md) |
| Feature 28 Sublayer 3F, cut 3 | [Stories, approved direction, corrective revisions and story batches](f28-3f-create-feature-r3-2026-12-19.md) |
| Feature 28 sublayers 3A–3E | [Sessions, external tools, handoffs and schedule recovery](f28-3a-3e-runtime-2026-12-20.md) |
| Feature 28 Q49 | [Offline limits and model-dependent calibration protocol](f28-3a-3e-limits-2026-12-20.md), [2026-12-21 live measured Q49 report (`codex-cli 0.179.0`, 24/24)](f28-3a-3e-limits-2026-12-21.md) |
| Feature 28 Sublayer 3G, BB1 | [Offline protocol and rehearsal](f28-3g-bb1-protocol-2026-12-18.md), [2026-12-21 live partial BB1, Codex provenance verification & forensics](f28-3g-bb1-2026-12-21.md) |
| Feature 28 Sublayer 3F, Forge / BB2 / BB3 | [2026-12-21 live partial Forge I0/R4, BB2/BB3, passive context telemetry & redundancy opportunities](f28-3f-forge-bb2-bb3-2026-12-21.md) |
| Feature 28 Sublayer 3F, cut 4 | [Architecture in Forge, deliberate breaks and delivery checks](f28-3f-create-feature-r4-2026-12-19.md) |
| Feature 28 offline protocols | [Forge and BB2](f28-3f-bb2-protocol-2026-12-19.md), [BB3](f28-3f-bb3-protocol-2026-12-19.md) and [pinned input manifest](f28-3f-forge-corpus-v1.json) |
| Feature 28 Sublayer 3F, cut 2 | [Prumo independent plan reviewer, `I9` + `N309` checklist, return loop, and `"Ask for another plan"`](f28-3f-create-feature-r2-2026-12-19.md) |
| Feature 28 Sublayers 3A and 3B | [Repository pipeline files, graph engine and return loop](f28-3a-3b-pipeline-files-and-loop-2026-12-17.md) |
| Feature 28 Sublayer 2D | [Timed terminal recording size & retention measurement](f28-2d-recording-size-2026-12-16.md) |
| Feature 28 Sublayer 2A | [Real CLI idle memory (0 tokens)](f28-2a-cli-idle-memory-2026-12-15.md) |
| Feature 28 Sublayer 1B | [Host write queue](f28-1b-m4-host-2026-12-14.md) ([JSON](f28-1b-m4-host-2026-12-14.json)), [CLI isolation](f28-1b-cli-isolation-2026-12-14.md) |
| Feature 28 Sublayer 0B: formal hardware baseline (`ikore.db` rollback vs WAL + WAL lifecycle/open-breakdown/connection-reuse `M1b`, CLI ceiling, resource-polling cost, `ikore-mcp` write queues, `EcoQoS`/CPU cap, `star-repair` batch, and `b2-p1` consolidation) | [2026-12-11 Sublayer 0B baseline](f28-0b-baseline-2026-12-11.md), [M1 database](f28-0b-m1-database-2026-12-11.md) ([JSON](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/f28-0b-m1-database-2026-12-11.json)), [M1b WAL lifecycle](f28-0b-m1b-wal-lifecycle-2026-12-11.md) ([JSON](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/f28-0b-m1b-wal-lifecycle-2026-12-11.json)), [M2 CLI ceiling](f28-0b-m2-cli-ceiling-2026-12-11.md) ([JSON](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/f28-0b-m2-cli-ceiling-2026-12-11.json)), [M3 resource cost](f28-0b-m3-resource-cost-2026-12-11.md) ([JSON](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/f28-0b-m3-resource-cost-2026-12-11.json)), [M4 bridge queues](f28-0b-m4-bridge-queues-2026-12-11.md) ([JSON](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/f28-0b-m4-bridge-queues-2026-12-11.json)), [M5 background & star-repair](f28-0b-m5-background-2026-12-11.md) ([JSON](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/f28-0b-m5-background-2026-12-11.json)) |
| Feature 28 Sublayer 0A: F25/F27 inventory, name-collision audit, and base contract consumption map | [2026-12-10 Sublayer 0A inventory](f28-0a-inventory-2026-12-10.md) |
| Sky Layer 5: paired Legacy vs Sky validation (`5-Q5` pass), calibration, experimental Lines, scale (`N=100..10,000` + HNSW), `S15` load (`5k`/`50k`), mutations, `e7`, paired pulsations, real `ReservationSystem` qualification (`5-Q23` correction, 2026-12-07), and refusal curve (`5-Q25`) | [2026-12-06 Layer 5 validation & 2026-12-07 correction report](sky-layer5-2026-12-06.md), [final paired data](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-layer5-2026-12-06-paired-final.json), [calibration & Lines](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-layer5-2026-12-06-calibration.json), [S15 5k](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-layer5-2026-12-06-s15-5000.json) / [S15 50k](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-layer5-2026-12-06-s15-50000.json), [real repo correction 2026-12-07](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-layer5-reservationsystem-correction-2026-12-07.json), [refusal curve 2026-12-07](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-layer5-2026-12-07-refusal-curve.json), [historical real repo 2026-12-06 *(vacuous summary)*](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-layer5-reservationsystem-2026-12-06.json) |
| Sky Layer 2, corrected release baseline, legacy deadline diagnosis, off-default ablations, rank metrics caveat, rebalanced v2 questions and repeated SQLite journals | [2026-11-30 baseline & v2 report](sky-baseline-layer2-2026-11-30.md), [ablation & diagnosis data](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-baseline-layer2-ablation-2026-11-30.json), [rebalanced v2 questions data](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/sky-baseline-layer2-questions-v2-2026-12-01.json) |
| Architecture and design | [Overview](../docs/architecture.md), [design summaries](../docs/adr/README.md) |
| Test commands and isolation | [Testing guide](../docs/testing.md) |
| Test environment: nextest tiers, database template, build profile, flaky causes | [2026-12-02 measurements](test-environment-2026-12-02.md) |
| Latest integrated baseline | [2026-10-17 merge](main-merge-validation-2026-10-17.md) |
| Cargo candidate validation, integrated with risk and reconciliation | [2026-10-26 implementation and qualification](cargo-validation-2026-10-26.md) |
| Contracts and terminal boundaries | [2026-10-23 implementation and validation](rust-boundaries-validation-2026-10-23.md), [test inventory](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/rust-boundaries-tests-2026-10-23.json) |
| Test workflow | [2026-10-15 validation](test-workflow-validation-2026-10-15.md) |
| Selectable local voice recognition | [2026-10-29 native Whisper replacement and qualification](whisper-cpp-validation-2026-10-29.md); [2026-10-26 historical Python medium validation](whisper-medium-validation-2026-10-26.md) |
| CLI process boundary | [Threat model](cli-threat-model.md) |
| Automatic Codex model verification | [2026-10-31 host-context rollout correction and validation](codex-host-context-model-evidence-2026-10-31.md) |
| Forge Incubation, file-path requests and context budget | [2026-10-31 follow-up correction and validation](forge-incubation-path-context-validation-2026-10-31.md) |
| Forge automatic destinations and batch admission | [2026-11-02 implementation and check status](forge-destinations-validation-2026-11-02.md) |
| Companion dock, decisions and paragraph layout | [Implementation and qualification](companion-dock-validation-2026-11-06.md), [2026-11-10 native inspection](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/companion-qualification-2026-11-09/native-paragraph-ba9bf15-2026-11-10/result.json), [2026-11-10 speed gate](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/companion-qualification-2026-11-09/speed-ba9bf15-2026-11-10/result.json) |
| Synchronization and human recovery | [Synchronization report](cerebro-sync-validation-2026-09-09.md) |
| Context telemetry and Learning | [Validation](learning-context-optimization.md) |
| Deterministic secret sanitization | [2026-10-22 implementation and validation](secret-sanitization-validation-2026-10-22.md) |
| Integrator review boundary and revision rounds | [2026-10-24 implementation and validation](review-policy-validation-2026-10-24.md) |
| Dependency advisories | [2026-10-24 lockfile remediation and validation](dependency-advisories-2026-10-24.md) |
| Review corrections (editor revisions, check output, quota client, voice setup) | [2026-10-25 implementation and validation](review-corrections-2026-10-25.md) |
| Execution mandates and approval receipts (ADR-035 M1) | [2026-10-26 implementation and validation](mandates-attestation-m1-validation-2026-10-26.md) |
| Trust layers (ADR-035 M2) | [2026-10-26 implementation and validation](mandates-attestation-m2-validation-2026-10-26.md) |
| Signed local attestation (ADR-036 M3) | [2026-10-26 implementation and validation](mandates-attestation-m3-validation-2026-10-26.md) |
| Just-in-time scope grants (ADR-035 M4) | [2026-10-29 implementation and validation](mandates-attestation-m4-validation-2026-10-29.md) |
| Feature 19 closing: threat model, governance metrics, visual pass (ADR-035, ADR-036 M5) | [2026-10-29 closing validation](mandates-attestation-m5-validation-2026-10-29.md) |
| Agent exchange baseline before ADR-037 M1 | [2026-10-29 gate and measurements](agent-exchange-baseline-2026-10-29.md), [fixture benchmark](stage-composition-benchmark-2026-10-29.md) |
| Provenance envelopes (ADR-037 M1) | [2026-10-30 implementation and validation](agent-exchange-m1-validation-2026-10-30.md), [fixture benchmark](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/agent-exchange-m1-benchmark-2026-10-30.json) |
| Durable exchange log and doorbell (ADR-037 M2) | [2026-10-30 implementation and validation](agent-exchange-m2-validation-2026-10-30.md) |
| Resume after workspace edits and pulsation digests (ADR-037 M3, M4) | [2026-10-30 implementation and validation](agent-exchange-m3-m4-validation-2026-10-30.md) |
| Agent exchange closing: reviewer kinds, threat model, measurements (ADR-037 M6) | [2026-10-30 closing validation](agent-exchange-closing-2026-10-30.md) |
| Frontier Harness I1: stable prompt prefixes and qualified cache coverage | [2026-10-31 implementation and validation](frontier-harness-i1-validation-2026-10-31.md) |
| Repository hygiene | [2026-10-17 change record](repository-hygiene-2026-10-17.md) |
| Canvas AI consent, publication and semantic editing | [2026-10-29 source publication and selected-tree qualification](canvas-ai-publication-2026-10-29.md), [earlier combined-checkout workflow](canvas-ai-workflow-validation-2026-10-28.md) |

## Historical design references

"Cérebro" / "Cerebro" names the maintainers' private design archive. Old report
titles, document identifiers and commit hashes retain that provenance. Those
references are historical citations, not prerequisites for building, testing or
contributing. Public explanations are in [docs/](../docs/architecture.md) and
[docs/adr/](../docs/adr/README.md); the private archive is not required.

Reports covering navigation/input/Forge refer to ADR-014–019 and companion
design notes. Start with the [navigation summary](../docs/adr/README.md#adr-015-navigation)
and [Forge authority](../docs/adr/README.md#adr-016-forge-analysis-authority),
then follow the local dated reports for executed evidence.

## Paths and integrity

During the 2026-10-17 hygiene pass, personal checkout prefixes in reports were
replaced with `<repo>` or local relative links. `<repo>/target/...` identifies a
path relative to the checkout used for the original validation; it does not
claim that temporary evidence is shipped in Git. Substitute your checkout when
reusing a recorded command. Machine-readable reports carry a `pathSanitization`
note where string values were changed.

During the crate rename (Phase 1: `hvc-*` to `ikore-*`), markdown link targets in
dated reports were updated to point to `crates/ikore-*/...` so that links remain
navigable from the repository root. Historical report text, test outputs, and
source fingerprints were preserved untouched.

Recorded source hashes, Git blob IDs, commit IDs, commands' outcomes, timings
and validation dates were retained. Edited report files naturally have different
file hashes; use the original commits when exact original report bytes matter.

Deleting current files does not remove their older versions from Git. The
hygiene change preserves the existing history, including earlier personal paths
and archived images. Their historical publication review remains pending.
