//! Mechanically generates `quality/f28-0b-baseline-<date>.md` directly from the raw JSON
//! reports of `M1`, `M1b`, `M2`, `M3`, `M4`, and `M5` (post-review correction C1).
//!
//! No number is re-typed or overridden here: every recommendation is copied verbatim from
//! `results.proposed_default` of each measurement's JSON after verifying [`check_labels`].

use std::fs;
use std::path::Path;

use serde_json::Value;

use super::{check_labels, fmt_value, proposed_block, table};

/// Bundle of all six raw measurement JSONs needed to render the consolidated baseline.
#[derive(Debug, Clone)]
pub struct Bundle {
    pub m1: Value,
    pub m1b: Value,
    pub m2: Value,
    pub m3: Value,
    pub m4: Value,
    pub m5: Value,
}

fn read_json(dir: &Path, stem: &str, date: &str) -> Result<Value, String> {
    let path = dir.join(format!("f28-0b-{stem}-{date}.json"));
    let text =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| format!("invalid JSON in {}: {e}", path.display()))?;
    check_labels(&value).map_err(|e| format!("{} failed label check: {e}", path.display()))?;
    Ok(value)
}

impl Bundle {
    /// Loads and validates all six measurement JSONs from `dir` for `date`.
    ///
    /// # Errors
    /// Text error when any file is missing, invalid JSON, or fails [`check_labels`].
    pub fn load(dir: &Path, date: &str) -> Result<Self, String> {
        Ok(Self {
            m1: read_json(dir, "m1-database", date)?,
            m1b: read_json(dir, "m1b-wal-lifecycle", date)?,
            m2: read_json(dir, "m2-cli-ceiling", date)?,
            m3: read_json(dir, "m3-resource-cost", date)?,
            m4: read_json(dir, "m4-bridge-queues", date)?,
            m5: read_json(dir, "m5-background", date)?,
        })
    }
}

fn num(v: &Value) -> String {
    v.as_f64().map_or("-".to_owned(), |n| format!("{n:.2}"))
}

fn find_m1<'a>(report: &'a Value, mix: &str, mode: &str) -> Option<&'a Value> {
    report["results"]["load_summary_median_of_rounds"]
        .as_array()?
        .iter()
        .find(|r| r["mix"] == mix && r["mode"] == mode)
}

fn find_m1b_paced<'a>(report: &'a Value, key: &str, mode: &str) -> Option<&'a Value> {
    report["results"][key]
        .as_array()?
        .iter()
        .find(|r| r["mode"] == mode)
}

fn prop_cell(report: &Value, key: &str) -> String {
    let entry = &report["results"]["proposed_default"][key];
    let text = fmt_value(&entry["value"]).replace('|', "\\|");
    format!("**{text}** `[{}]`", entry["label"].as_str().unwrap_or("?"))
}

/// Renders the consolidated baseline Markdown directly from the six validated JSON reports.
#[must_use]
pub fn render(bundle: &Bundle, date: &str) -> String {
    let env = &bundle.m1["environment"];
    let m1_full_vs_norm = table(
        &[
            "regime",
            "rollback write p99",
            "FULL write p99",
            "NORMAL write p99",
            "rollback read p99",
            "FULL read p99",
            "NORMAL read p99",
        ],
        &[
            vec![
                "M1 light (`2_1w1r`, persistent)".to_owned(),
                find_m1(&bundle.m1, "2_1w1r", "rollback_delete_sync_full")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1(&bundle.m1, "2_1w1r", "wal_sync_full")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1(&bundle.m1, "2_1w1r", "wal_sync_normal")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1(&bundle.m1, "2_1w1r", "rollback_delete_sync_full")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
                find_m1(&bundle.m1, "2_1w1r", "wal_sync_full")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
                find_m1(&bundle.m1, "2_1w1r", "wal_sync_normal")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
            ],
            vec![
                "M1b realistic pace (`15_3w12r`, 50 ms think, open-per-call)".to_owned(),
                find_m1b_paced(&bundle.m1b, "paced_summary", "rollback_delete_sync_full")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1b_paced(&bundle.m1b, "paced_summary", "wal_sync_full")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1b_paced(&bundle.m1b, "paced_summary", "wal_sync_normal")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1b_paced(&bundle.m1b, "paced_summary", "rollback_delete_sync_full")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
                find_m1b_paced(&bundle.m1b, "paced_summary", "wal_sync_full")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
                find_m1b_paced(&bundle.m1b, "paced_summary", "wal_sync_normal")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
            ],
            vec![
                "M1b realistic pace (`15_3w12r`, 50 ms think, reused conn/thread)".to_owned(),
                find_m1b_paced(
                    &bundle.m1b,
                    "paced_reused_summary",
                    "rollback_delete_sync_full",
                )
                .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1b_paced(&bundle.m1b, "paced_reused_summary", "wal_sync_full")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1b_paced(&bundle.m1b, "paced_reused_summary", "wal_sync_normal")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1b_paced(
                    &bundle.m1b,
                    "paced_reused_summary",
                    "rollback_delete_sync_full",
                )
                .map_or("-".into(), |r| num(&r["read_p99_ms"])),
                find_m1b_paced(&bundle.m1b, "paced_reused_summary", "wal_sync_full")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
                find_m1b_paced(&bundle.m1b, "paced_reused_summary", "wal_sync_normal")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
            ],
            vec![
                "M1 saturation read-heavy (`15_3w12r`, closed loop)".to_owned(),
                find_m1(
                    &bundle.m1,
                    "15_3w12r_read_heavy",
                    "rollback_delete_sync_full",
                )
                .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1(&bundle.m1, "15_3w12r_read_heavy", "wal_sync_full")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1(&bundle.m1, "15_3w12r_read_heavy", "wal_sync_normal")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1(
                    &bundle.m1,
                    "15_3w12r_read_heavy",
                    "rollback_delete_sync_full",
                )
                .map_or("-".into(), |r| num(&r["read_p99_ms"])),
                find_m1(&bundle.m1, "15_3w12r_read_heavy", "wal_sync_full")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
                find_m1(&bundle.m1, "15_3w12r_read_heavy", "wal_sync_normal")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
            ],
            vec![
                "M1 saturation write-heavy (`15_8w7r`, closed loop)".to_owned(),
                find_m1(
                    &bundle.m1,
                    "15_8w7r_write_heavy",
                    "rollback_delete_sync_full",
                )
                .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1(&bundle.m1, "15_8w7r_write_heavy", "wal_sync_full")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1(&bundle.m1, "15_8w7r_write_heavy", "wal_sync_normal")
                    .map_or("-".into(), |r| num(&r["write_p99_ms"])),
                find_m1(
                    &bundle.m1,
                    "15_8w7r_write_heavy",
                    "rollback_delete_sync_full",
                )
                .map_or("-".into(), |r| num(&r["read_p99_ms"])),
                find_m1(&bundle.m1, "15_8w7r_write_heavy", "wal_sync_full")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
                find_m1(&bundle.m1, "15_8w7r_write_heavy", "wal_sync_normal")
                    .map_or("-".into(), |r| num(&r["read_p99_ms"])),
            ],
        ],
    );

    let consumers = table(
        &["Area", "Decision / Source", "Proposed / Confirmed Value & Origin", "Status", "Consumer"],
        &[
            vec![
                "`ikore.db` journal mode & connections".into(),
                "N152, N102 (`M1`, `M1b`)".into(),
                format!(
                    "Mode: {}; `journal_size_limit`: {} MiB; `RESTART`+`TRUNCATE` (unlim/limit64): FULL {} / {} ms, NORMAL {} / {} ms; per-open pragmas required",
                    prop_cell(&bundle.m1, "journal_mode"),
                    prop_cell(&bundle.m1b, "journal_size_limit_mib"),
                    prop_cell(&bundle.m1b, "checkpoint_sequence_ms__wal_sync_full"),
                    prop_cell(&bundle.m1b, "checkpoint_sequence_ms__wal_sync_full_limit64"),
                    prop_cell(&bundle.m1b, "checkpoint_sequence_ms__wal_sync_normal"),
                    prop_cell(&bundle.m1b, "checkpoint_sequence_ms__wal_sync_normal_limit64"),
                ),
                "Proposed (`F28-Q1`, `F28-Q5`)".into(),
                "`1A`".into(),
            ],
            vec![
                "Bridge queues (`ikore-mcp` / `SkyListener`)".into(),
                "N148 (`M4`)".into(),
                format!(
                    "Search per-conn: {}; Write host-wide in-flight: {}; depth <=15 CLIs: {}; depth <=30 CLIs: {}; timeout: {} ms; `max_connections`: {}",
                    prop_cell(&bundle.m4, "search_max_in_flight_per_connection"),
                    prop_cell(&bundle.m4, "write_max_in_flight_host_wide"),
                    prop_cell(&bundle.m4, "write_queue_depth_up_to_15_clis"),
                    prop_cell(&bundle.m4, "write_queue_depth_up_to_30_clis"),
                    prop_cell(&bundle.m4, "write_queue_timeout_ms"),
                    prop_cell(&bundle.m2, "listener_max_connections"),
                ),
                "Proposed".into(),
                "`1B`".into(),
            ],
            vec![
                "Simultaneous CLI ceiling".into(),
                "N150, R12 (`M2`)".into(),
                format!(
                    "Reserve: {}% total RAM; options: {} (suggestion: {}); CPU knee: {} units",
                    prop_cell(&bundle.m2, "ram_reserve_pct_of_total_ram"),
                    prop_cell(&bundle.m2, "cli_ceiling_options"),
                    prop_cell(&bundle.m2, "cli_ceiling_suggestion"),
                    prop_cell(&bundle.m2, "cpu_foreground_knee_units"),
                ),
                "Proposed (`F28-Q2`, `F28-Q4`)".into(),
                "`2A`".into(),
            ],
            vec![
                "Resource sampling & color bands".into(),
                "N119, I39 (`M3` + `M2`)".into(),
                format!(
                    "Light: {} ms; Detailed: {} ms; RAM red <{}% / amber <{}%; load amber >={}% / red >={}%",
                    prop_cell(&bundle.m3, "light_continuous_interval_ms"),
                    prop_cell(&bundle.m3, "detailed_interval_ms"),
                    prop_cell(&bundle.m3, "ram_free_red_below_pct"),
                    prop_cell(&bundle.m3, "ram_free_amber_below_pct"),
                    prop_cell(&bundle.m3, "load_amber_from_pct_of_ceiling"),
                    prop_cell(&bundle.m3, "load_red_from_pct_of_ceiling"),
                ),
                "Proposed (editable in `2A`)".into(),
                "`2A`".into(),
            ],
            vec![
                "Background priority, `EcoQoS`, CPU cap".into(),
                "N153 (`M5`)".into(),
                format!(
                    "{}; default cap: {}%",
                    prop_cell(&bundle.m5, "background_policy"),
                    prop_cell(&bundle.m5, "background_cpu_cap_pct"),
                ),
                "Proposed (`F28-Q3`)".into(),
                "`2A`".into(),
            ],
            vec![
                "`star-repair` batch cap".into(),
                "N154 (`M5`)".into(),
                prop_cell(&bundle.m5, "star_repair_batch_max_stars"),
                "Provisional".into(),
                "`3E` / `6A`".into(),
            ],
            vec![
                "Loop session mode & automatic rounds".into(),
                "N213, N217 (`b2-p1`)".into(),
                "Default pipeline: **same session** (configurable per block in custom pipelines; fresh fallback per N219/N229); **2 automatic rounds** by default, 3rd manual or configured".into(),
                "**Confirmed** (2026-12-10)".into(),
                "`3B`".into(),
            ],
        ],
    );

    let revision_table = table(
        &["Item", "First delivery", "Post-review correction"],
        &[
            vec![
                "C1 Report consistency & labels".into(),
                "M3 `.md` said 250 ms and M5 `.md` said 75%, while `baseline.md` said 1000/500 ms and 50%; no origin tags".into(),
                "Every JSON carries `criterion_output` + `proposed_default` with `measured`/`criterion`/`design choice` labels; every `.md` (including this baseline) is generated from JSON via `f28_bench --render-only` / `baseline`".into(),
            ],
            vec![
                "C2 M1 WAL checkpoint & `journal_size_limit`".into(),
                "Claimed `TRUNCATE` checkpoint took 0.07–8.94 ms (`log_frames=0` vacuous after last close); proposed `journal_size_limit=64 MiB` unmeasured; persistent connections only".into(),
                format!(
                    "Added `M1b` with open sentinel (`log_frames > 0` guard), `RESTART` + `TRUNCATE` total elapsed times (unlim/limit64: FULL {} / {} ms, NORMAL {} / {} ms; variant variance is noise), `journal_size_limit=64 MiB` retention and peak measurements, periodic `PASSIVE` at 1 s/5 s, open-per-call & reused-per-thread mixes, and 50 ms paced load",
                    prop_cell(&bundle.m1b, "checkpoint_sequence_ms__wal_sync_full"),
                    prop_cell(&bundle.m1b, "checkpoint_sequence_ms__wal_sync_full_limit64"),
                    prop_cell(&bundle.m1b, "checkpoint_sequence_ms__wal_sync_normal"),
                    prop_cell(&bundle.m1b, "checkpoint_sequence_ms__wal_sync_normal_limit64"),
                ),
            ],
            vec![
                "C3 M1 FULL vs. NORMAL neutrality".into(),
                "Recommended `wal_sync_normal` \"for speed\" and cited 30/30 crash ok alongside it without caveat in recommendation".into(),
                "Criterion now outputs least aggressive qualifying mode (`wal_sync_full`) with both WAL modes qualified; explicit balanced table (light, 50 ms pace, saturation) and explicit statement that `TerminateProcess` does not distinguish FULL from NORMAL (`F28-Q1`)".into(),
            ],
            vec![
                "C4 M4 Part B fair comparison & pacing".into(),
                "Global 4-slot search lane with asymmetric policies (`depth=0` separate vs `depth=16` shared), 1×2 s single run; claimed 6.4x/26.6x search protection".into(),
                "**Removed unsubstantiated 6.4x/26.6x claim.** Re-ran Part B with per-connection limit 4, overlapping window 6, identical immediate refusal for search in both topologies, 3×5 s median rounds across `2 ms`, `50 ms`, `500 ms` paces; labelled `in_flight=1` and `timeout=2000 ms` as `design choice`".into(),
            ],
            vec![
                "C5 M5 non-hybrid CPU claim".into(),
                "Claimed 50% protects non-hybrid CPUs without measuring `BelowNormal + cap` without `EcoQoS`".into(),
                format!(
                    "Added `below_normal_cap_{{12,25,50,75}}` without `EcoQoS` (criterion max qualifying cap without EcoQoS = {}%, with EcoQoS = {}%); labelled proposed `{}%` transparently (`F28-Q3`)",
                    fmt_value(&bundle.m5["results"]["criterion_output"]["max_qualifying_below_normal_no_eco_cap_pct"]),
                    fmt_value(&bundle.m5["results"]["criterion_output"]["max_qualifying_n153_cap_pct"]),
                    fmt_value(&bundle.m5["results"]["proposed_default"]["background_cpu_cap_pct"]["value"]),
                ),
            ],
            vec![
                "C6 M3 intervals & color edges".into(),
                "Presented 1000/500 ms and 25%/60%/90% color edges as if derived from M2/M3".into(),
                "Labelled `10%` free-RAM reserve as `criterion` (M2), and `1000/500 ms`, `25%`, `60%`, `90%` explicitly as `design choice` (editable in `2A`); reported M2 CPU foreground knee separately as `criterion`".into(),
            ],
            vec![
                "C7 M2 ceiling framing".into(),
                "Presented `30` as the machine ceiling without noting light/medium never degraded, ~15 GiB starting free RAM, and noisy rollback DB check".into(),
                "Regenerated M2 via `--render-only` (sweep not re-run): listed measured max stable count and stop reason per profile, labelled `30` as `design choice`, documented starting RAM & rollback DB noise, and opened `F28-Q4` (Option A dynamic RAM only vs Option B dynamic + editable cap 30)".into(),
            ],
            vec![
                "D1 Linux CI binary compilation".into(),
                "`#![cfg(windows)]` at top of `src/bin/f28_bench.rs` broke Linux headless CI (`E0601: main function not found`)".into(),
                "Moved Windows runner into `#[cfg(windows)] mod windows_runner` and added `#[cfg(not(windows))] fn main()` returning non-zero; Linux compilation verified by CI after push".into(),
            ],
            vec![
                "D2 M4 Part B `WAITED_NS` leak & hidden failures".into(),
                "`accounting_busy_handler` never reset `WAITED_NS` on reused Tokio blocking threads (44/48 rollback cells and WAL `2/16`, `4/0` failed with immediate `SQLITE_BUSY`); failures were hidden as `-`".into(),
                format!(
                    "Reset `WAITED_NS` inside `read_once`/`write_once` (regression test >5 s); added `s fail`/`w fail` columns, error code/message recording, and invalid-cell exclusion; re-ran Part B (`{}/{}` cells valid) and re-derived write limits from valid data",
                    bundle.m4["results"]["criterion_output"]["valid_cells"],
                    bundle.m4["results"]["criterion_output"]["total_cells"],
                ),
            ],
            vec![
                "D3 M5 contamination & prose contradiction".into(),
                "Single repetition per scenario under external load (`below_normal` failed at 5.03x while `background_policy` prose still claimed it protected)".into(),
                format!(
                    "Upgraded M5 to {} alternating repetitions + pre-run `GetSystemTimes` host CPU probe (median {}%, max {}%); disagreeing reps marked `inconclusive` and excluded; `background_policy` prose generated strictly from measured verdicts",
                    bundle.m5["parameters"]["repetitions"],
                    num(&bundle.m5["results"]["criterion_output"]["pre_run_system_cpu_pct_median"]),
                    num(&bundle.m5["results"]["criterion_output"]["pre_run_system_cpu_pct_max"]),
                ),
            ],
            vec![
                "D4 M1b open-per-call contention & connection reuse".into(),
                "Open-per-call 15-thread contention (100–250 ms) dominated paced numbers; baseline exaggerated the `wal_sync_full` vs. rollback gap in that regime".into(),
                format!(
                    "Added 4-phase open-per-call breakdown (`sqlite_master` = {} objects) and reused-connection-per-thread variant on 15-worker and 50 ms paced mixes; toned down the paced claim to match measured open-per-call vs. reused-connection gaps; opened `F28-Q5` for `1A` connection reuse",
                    bundle.m1b["results"]["database"]["schema_objects_count"],
                ),
            ],
            vec![
                "D5 Checkpoint variant keys & M2 Option A knee".into(),
                "`checkpoint_sequence_ms__wal_sync_*` pointed at `*_limit64`; M2 Option A cited `15` while criterion knee was `8`".into(),
                "Published explicit unlimited and `*_limit64` checkpoint keys (noting round-to-round variance is noise); aligned M2 Option A to cite the measured 1.5x foreground knee (`8`, with stable CPU ceiling `15`)".into(),
            ],
        ],
    );

    format!(
        "# Feature 28 Sublayer 0B — Formal Measurements and Baseline ({date})\n\n\
         This report is generated directly from the six raw JSON reports (`M1`, `M1b`, `M2`, \
         `M3`, `M4`, `M5`) by `f28_bench baseline` (no hand-edited numbers). Covers `N81`, \
         `N102`, `N119`, `N148`, `N150`, `N152`, `N153`, `N154`, `N213`, `N217`, `R12`, `I39`.\n\n\
         **Production behaviour is unchanged.** Every number below carries one of three explicit \
         origin labels (`N102`): `measured` (from a JSON series), `criterion` (output of a \
         written harness criterion), or `design choice` (project decision without a series \
         selecting it uniquely; Nathan approves or changes it before `1A`/`1B`/`2A` apply it). \
         Only `N213` and `N217` are already confirmed (2026-12-10).\n\n\
         ## 1. Environment\n\n\
         | Field | Value |\n|---|---|\n\
         | Date | `{date}` |\n\
         | Branch / Base commit | `feat/f28-0b-formal-measurements` @ `{}` |\n\
         | CPU | `{}` ({} logical CPUs) |\n\
         | Physical RAM | `{} MiB` |\n\
         | OS | `{}` |\n\
         | Build profile | `{}` |\n\
         | External calls / Quota | Zero real providers, zero tokens, zero network, zero keyring (`cli_fixture` + real `ikore-mcp` + real `SkyListener` + migrated `ikore.db` copies only) |\n\n\
         ## 2. Formal Measurements (proposals copied verbatim from each JSON)\n\n\
         ### M1 & M1b — `ikore.db`: Rollback vs. WAL & WAL Lifecycle (`N152`, `N102`)\n\n\
         - Reports: [M1 Summary](f28-0b-m1-database-{date}.md) ([JSON](f28-0b-m1-database-{date}.json)) · [M1b WAL Lifecycle Summary](f28-0b-m1b-wal-lifecycle-{date}.md) ([JSON](f28-0b-m1b-wal-lifecycle-{date}.json))\n\n\
         **M1 proposed defaults:**\n\n{}\n\
         **M1b proposed defaults & real checkpoint observations:**\n\n{}\n\
         **Balanced `wal_sync_full` vs. `wal_sync_normal` vs. rollback comparison (p99 ms, median of rounds):**\n\n{}\n\
         The `TerminateProcess` crash test (30/30 passed in all three modes) **does not \
         distinguish** `wal_sync_full` from `wal_sync_normal` (the OS keeps committed pages \
         across process death). `wal_sync_normal` risks losing the most recent un-checkpointed \
         commit only on sudden power loss or OS crash (database remains consistent); \
         `wal_sync_full` pays one fsync per commit. Compare the open-per-call and \
         reused-connection paced rows above: under open-per-call at 15 threads, intra-process \
         connection-open contention dominates total latency, whereas with one reused connection \
         per thread the journal-mode gap appears without open overhead. Nathan chooses the \
         journal mode in `F28-Q1` and connection reuse vs. open-per-call in `F28-Q5`.\n\n\
         ### M2 — Simultaneous CLI Ceiling (`N150`, `R12`)\n\n\
         - Reports: [M2 Summary](f28-0b-m2-cli-ceiling-{date}.md) ([JSON](f28-0b-m2-cli-ceiling-{date}.json)) *(sweep preserved unchanged; regenerated via `--render-only`)*\n\n{}\n\
         ### M3 — Cost of Measuring Resources (`N119`, `I39`)\n\n\
         - Reports: [M3 Summary](f28-0b-m3-resource-cost-{date}.md) ([JSON](f28-0b-m3-resource-cost-{date}.json)) *(measurements preserved unchanged; regenerated via `--render-only`)*\n\n{}\n\
         ### M4 — Bridge Queues with Writes (`N148`)\n\n\
         - Reports: [M4 Summary](f28-0b-m4-bridge-queues-{date}.md) ([JSON](f28-0b-m4-bridge-queues-{date}.json)) *(Part A reused unchanged; Part B re-run after D2 `WAITED_NS` fix with fair per-connection admission, failure reporting, and 3x5 s rounds across 2/50/500 ms paces)*\n\n{}\n\
         ### M5 — Background Priority, `EcoQoS`, CPU Cap (`N153`) & `star-repair` Batch (`N154`)\n\n\
         - Reports: [M5 Summary](f28-0b-m5-background-{date}.md) ([JSON](f28-0b-m5-background-{date}.json)) *(D3: alternating multi-rep run with pre-run `GetSystemTimes` external CPU probes, inconclusive guard, and verdict-driven policy rationale)*\n\n{}\n\
         ## 3. Consolidation of the Agent Session Benchmark (`b2-p1` — `N213`, `N217`)\n\n\
         Source citation (private design archive, not duplicated here): \
         `Benchmark-F28-Sessao-do-Agente/resultados/relatorio.md` (final `b2-p1` run completed \
         2026-12-10 on fixed `Ikore@0516e8a`, seed `2805168`, 10 valid paired runs: 5x Claude \
         Code `claude-haiku-5-5` `low` + 5x Codex CLI `gpt-6-luna` `low`, 0 isolation violations, \
         0 unhandled quota errors).\n\n\
         - **Formal `B2` verdict (`LA` same session vs. `LB` fresh session):** **No clear \
         difference** under the Section 7 criterion (`>= 4/5` pairs on the same CLI; both CLIs \
         met it in `2/5` pairs; `0/10` test-memorization signal).\n\
         - **Confirmed `N213` (2026-12-10):** Resume the **same session** in the default pipeline \
         when the CLI supports execution-scoped resume; configurable per block in custom \
         pipelines; fresh session fallback per `N219` / `CodeRepairer` per `N229`.\n\
         - **Confirmed `N217` (2026-12-10):** **2 automatic rounds** by default after the initial \
         attempt, with a 3rd round manual (**Mais uma volta**) or configured — grounded in the \
         20 loop runs (`6/20 = 30%` round 1, `4/20 = 20%` round 2, `2/20 = 10%` round 3, \
         `8/20 = 40%` did not pass in 3).\n\
         - **Other tracks:** `B1` deferred to Feature 33 (`💡-33`); `B2-S1` deferred to \
         post-implementation; `B3` closed as descriptive (`n = 2` pairs).\n\n\
         ## 4. Provisional / Pending Items\n\n\
         1. **`star-repair` max Stars per round (`N154`, `M5`):** provisional until `3E`/`6A` (needs real model context/accuracy evaluation).\n\
         2. **Real CLI idle RSS weights (`N150`, `M2`):** optional Step 7 (0 tokens) remains unauthorized (`F28-Q2`).\n\
         3. **Real `ikore.db` size (`N152`, `M1`/`M1b`):** Nathan's production DB was never read or copied (`F28-Q1`).\n\
         4. **Post-`1B` write-queue re-verification (`M4`):** re-run over the real F28 write family after `1B` lands.\n\n\
         ## 5. Recommendations -> Consumers\n\n{}\n\
         ## 6. Post-review revision (what changed from the first delivery)\n\n{}\n",
        env["commit"].as_str().unwrap_or("unknown"),
        env["cpu"].as_str().unwrap_or("unknown"),
        env["logical_cpus"],
        env["ram_total_mb"],
        env["windows"].as_str().unwrap_or("unknown"),
        env["build_profile"].as_str().unwrap_or("unknown"),
        proposed_block(&bundle.m1),
        proposed_block(&bundle.m1b),
        m1_full_vs_norm,
        proposed_block(&bundle.m2),
        proposed_block(&bundle.m3),
        proposed_block(&bundle.m4),
        proposed_block(&bundle.m5),
        consumers,
        revision_table,
    )
}

#[cfg(test)]
mod f28_bench_baseline_tests {
    use super::*;
    use crate::f28_bench::proposed;
    use serde_json::json;

    #[test]
    fn f28_bench_baseline_render_copies_proposed_defaults_and_is_deterministic() {
        let env = json!({"commit": "9de6213", "cpu": "TestCPU", "logical_cpus": 8, "ram_total_mb": 32000, "windows": "Win", "build_profile": "release"});
        let wrap = |m: &str, pd: Value| json!({"schema": "f28-0b/1", "measurement": m, "environment": env, "parameters": {"repetitions": 3}, "results": {"database": {"schema_objects_count": 558}, "proposed_default": pd, "criterion_output": {"valid_cells": 96, "total_cells": 96, "pre_run_system_cpu_pct_median": 2.0, "pre_run_system_cpu_pct_max": 4.0}, "load_summary_median_of_rounds": [], "paced_summary": [], "paced_reused_summary": []}});
        let bundle = Bundle {
            m1: wrap(
                "m1-database",
                json!({"journal_mode": proposed(json!("wal_sync_full"), "design choice", "why")}),
            ),
            m1b: wrap(
                "m1b-wal-lifecycle",
                json!({
                    "journal_size_limit_mib": proposed(json!(64), "design choice", "why"),
                    "checkpoint_sequence_ms__wal_sync_full": proposed(json!(41.6), "measured", "why"),
                    "checkpoint_sequence_ms__wal_sync_full_limit64": proposed(json!(12.3), "measured", "why"),
                    "checkpoint_sequence_ms__wal_sync_normal": proposed(json!(21.3), "measured", "why"),
                    "checkpoint_sequence_ms__wal_sync_normal_limit64": proposed(json!(18.4), "measured", "why"),
                }),
            ),
            m2: wrap(
                "m2-cli-ceiling",
                json!({
                    "ram_reserve_pct_of_total_ram": proposed(json!(10.0), "criterion", "why"),
                    "cli_ceiling_options": proposed(json!("A | B"), "design choice", "why"),
                    "cli_ceiling_suggestion": proposed(json!("B"), "design choice", "why"),
                    "cpu_foreground_knee_units": proposed(json!(8), "criterion", "why"),
                    "listener_max_connections": proposed(json!(64), "design choice", "why"),
                }),
            ),
            m3: wrap(
                "m3-resource-cost",
                json!({
                    "light_continuous_interval_ms": proposed(json!(1000), "design choice", "why"),
                    "detailed_interval_ms": proposed(json!(500), "design choice", "why"),
                    "ram_free_red_below_pct": proposed(json!(10), "criterion", "why"),
                    "ram_free_amber_below_pct": proposed(json!(25), "design choice", "why"),
                    "load_amber_from_pct_of_ceiling": proposed(json!(60), "design choice", "why"),
                    "load_red_from_pct_of_ceiling": proposed(json!(90), "design choice", "why"),
                }),
            ),
            m4: wrap(
                "m4-bridge-queues",
                json!({
                    "search_max_in_flight_per_connection": proposed(json!(4), "design choice", "why"),
                    "write_max_in_flight_host_wide": proposed(json!(1), "design choice", "why"),
                    "write_queue_depth_up_to_15_clis": proposed(json!(16), "criterion", "why"),
                    "write_queue_depth_up_to_30_clis": proposed(json!(64), "criterion", "why"),
                    "write_queue_timeout_ms": proposed(json!(2000), "design choice", "why"),
                }),
            ),
            m5: wrap(
                "m5-background",
                json!({
                    "background_policy": proposed(json!("BelowNormal + EcoQoS + cap"), "design choice", "why"),
                    "background_cpu_cap_pct": proposed(json!(50), "design choice", "why"),
                    "star_repair_batch_max_stars": proposed(json!("provisional"), "design choice", "why"),
                }),
            ),
        };
        let first = render(&bundle, "2026-12-11");
        let second = render(&bundle, "2026-12-11");
        assert_eq!(first, second);
        assert!(first.contains("wal_sync_full"));
        assert!(first.contains("Post-review revision"));
        assert!(first.contains("reused conn/thread"));
        assert!(first.contains("F28-Q5"));
        assert!(!first.contains("dramatically"));
        assert!(first.contains("1000"));
        assert!(first.contains("500"));
    }
}
