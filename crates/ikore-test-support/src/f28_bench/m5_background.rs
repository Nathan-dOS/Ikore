//! M5: background priority, `EcoQoS` and the CPU cap (N153), plus what is measurable about the
//! `star-repair` batch without a model (N154; post-review corrections C1 and C5).
//!
//! The foreground is a synthetic event (a fixed work unit every 20 ms on a normal-priority
//! thread). Background load is `f28-load` workers at 100% duty. Scenarios sweep:
//! * `normal`, `below_normal`, `eco_qos`, `below_normal_eco_qos`;
//! * `normal_cap_{12,25,50,75}` (cap alone, no priority/EcoQoS);
//! * `below_normal_cap_{12,25,50,75}` (`BelowNormal` + cap WITHOUT `EcoQoS` — C5 proxy for
//!   non-hybrid CPUs without E-cores);
//! * `below_normal_eco_qos_cap_{12,25,50,75}` (full N153 stack).

use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::probe::{calibrate_work, run_probe, spawn_load, stop_all, wait_ready};
use super::win::{self, Job, Priority, ProcessQuery};
use super::{
    SeededRng, envelope, flag_or, fmt_value, percentile, proposed, proposed_block, summary_json,
    table,
};
use crate::sky_bench::Corpus;

#[derive(Debug, Clone)]
pub struct Params {
    pub background_processes: usize,
    pub caps_percent: Vec<u32>,
    pub probe_secs: u64,
    pub warmup_ms: u64,
    pub event_ms: f64,
    /// Foreground p99 may grow at most this share over the no-background run.
    pub tolerance: f64,
    /// Proposed default editable CPU cap (recorded in JSON; design choice when series allows more).
    pub proposed_bg_cap_pct: u32,
    pub batch_sizes: Vec<usize>,
    pub batch_repeats: usize,
    pub seed: u64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            background_processes: std::thread::available_parallelism().map_or(8, usize::from) * 2,
            caps_percent: vec![12, 25, 50, 75],
            probe_secs: 8,
            warmup_ms: 500,
            event_ms: 2.0,
            tolerance: 0.25,
            proposed_bg_cap_pct: 50,
            batch_sizes: vec![1, 5, 10, 25, 50, 100, 200],
            batch_repeats: 200,
            seed: 28_005,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Scenario {
    priority: Priority,
    eco: bool,
    cap: Option<u32>,
}

fn scenarios(caps: &[u32]) -> Vec<(String, Scenario)> {
    let mut list = vec![
        (
            "normal".to_owned(),
            Scenario {
                priority: Priority::Normal,
                eco: false,
                cap: None,
            },
        ),
        (
            "below_normal".to_owned(),
            Scenario {
                priority: Priority::BelowNormal,
                eco: false,
                cap: None,
            },
        ),
        (
            "eco_qos".to_owned(),
            Scenario {
                priority: Priority::Normal,
                eco: true,
                cap: None,
            },
        ),
        (
            "below_normal_eco_qos".to_owned(),
            Scenario {
                priority: Priority::BelowNormal,
                eco: true,
                cap: None,
            },
        ),
    ];
    for &cap in caps {
        list.push((
            format!("normal_cap_{cap}"),
            Scenario {
                priority: Priority::Normal,
                eco: false,
                cap: Some(cap),
            },
        ));
        list.push((
            format!("below_normal_cap_{cap}"),
            Scenario {
                priority: Priority::BelowNormal,
                eco: false,
                cap: Some(cap),
            },
        ));
        list.push((
            format!("below_normal_eco_qos_cap_{cap}"),
            Scenario {
                priority: Priority::BelowNormal,
                eco: true,
                cap: Some(cap),
            },
        ));
    }
    list
}

fn background_cpu(children: &[Child]) -> Duration {
    children
        .iter()
        .filter_map(|child| ProcessQuery::open(child.id()).ok())
        .filter_map(|query| query.cpu_time().ok())
        .sum()
}

fn run_scenario(
    fixture: &Path,
    params: &Params,
    scenario: Option<Scenario>,
    iterations: u64,
) -> Result<Value, String> {
    let mut children: Vec<Child> = Vec::new();
    let job = Job::create().map_err(|e| e.to_string())?;
    if let Some(scenario) = scenario {
        for _ in 0..params.background_processes {
            let child = spawn_load(fixture, 0, 100)?;
            let handle = child.as_raw_handle();
            job.assign(handle).map_err(|e| format!("assign: {e}"))?;
            win::set_priority(handle, scenario.priority).map_err(|e| format!("priority: {e}"))?;
            if scenario.eco {
                win::set_eco_qos(handle, true).map_err(|e| format!("EcoQoS: {e}"))?;
            }
            children.push(child);
        }
        if let Some(cap) = scenario.cap {
            job.set_cpu_hard_cap_percent(cap)
                .map_err(|e| format!("cpu cap: {e}"))?;
        }
        for child in &children {
            wait_ready(child, 0, Duration::from_secs(20))?;
        }
        let _ = run_probe(
            Duration::from_millis(params.warmup_ms),
            Duration::from_millis(20),
            iterations,
        );
    }
    let before = background_cpu(&children);
    let started = Instant::now();
    let samples = run_probe(
        Duration::from_secs(params.probe_secs),
        Duration::from_millis(20),
        iterations,
    );
    let wall = started.elapsed();
    let used = background_cpu(&children).saturating_sub(before);
    stop_all(&mut children);
    job.terminate();
    Ok(json!({
        "event_ms": summary_json(&samples.event_ms),
        "wake_lateness_ms": summary_json(&samples.lateness_ms),
        "background_cpu_cores": used.as_secs_f64() / wall.as_secs_f64(),
        "background_cpu_pct_of_machine": used.as_secs_f64() / wall.as_secs_f64()
            / std::thread::available_parallelism().map_or(1, usize::from) as f64 * 100.0,
    }))
}

/// Scenario with the most background CPU whose foreground event p99 stays within `tolerance`
/// of `baseline_p99`.
#[must_use]
pub fn recommend_background(
    results: &[(String, f64, f64)],
    baseline_p99: f64,
    tolerance: f64,
) -> Option<String> {
    results
        .iter()
        .filter(|(_, p99, _)| *p99 <= baseline_p99 * (1.0 + tolerance))
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(label, _, _)| label.clone())
}

/// Largest cap in `prefix` (`below_normal_eco_qos_cap_` or `below_normal_cap_`) whose
/// foreground event p99 stays within `tolerance` of `baseline_p99`.
#[must_use]
pub fn recommend_cap_for_prefix(
    results: &[(String, f64, f64)],
    prefix: &str,
    baseline_p99: f64,
    tolerance: f64,
) -> Option<u32> {
    results
        .iter()
        .filter_map(|(label, p99, _)| {
            let cap = label.strip_prefix(prefix)?.parse::<u32>().ok()?;
            (*p99 <= baseline_p99 * (1.0 + tolerance)).then_some(cap)
        })
        .max()
}

/// Largest qualifying N153 cap (`below_normal_eco_qos_cap_*`).
#[must_use]
pub fn recommend_n153_cap(
    results: &[(String, f64, f64)],
    baseline_p99: f64,
    tolerance: f64,
) -> Option<u32> {
    recommend_cap_for_prefix(
        results,
        "below_normal_eco_qos_cap_",
        baseline_p99,
        tolerance,
    )
}

/// Largest qualifying cap WITHOUT `EcoQoS` (`below_normal_cap_*`, proxy for non-hybrid CPUs).
#[must_use]
pub fn recommend_below_normal_cap(
    results: &[(String, f64, f64)],
    baseline_p99: f64,
    tolerance: f64,
) -> Option<u32> {
    recommend_cap_for_prefix(results, "below_normal_cap_", baseline_p99, tolerance)
}

// ---------------------------------------------------------------- star-repair batch

fn markdown_units(root: &Path) -> Vec<Value> {
    let mut files: Vec<PathBuf> = walkdir::WalkDir::new(root.join("docs"))
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "md"))
        .map(walkdir::DirEntry::into_path)
        .collect();
    files.push(root.join("AGENTS.md"));
    files.sort();
    let mut units = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let relative = file
            .strip_prefix(root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        let (mut heading, mut body) = (String::new(), String::new());
        let mut flush = |heading: &str, body: &mut String| {
            if body.trim().len() >= 40 {
                units.push(json!({
                    "path": relative,
                    "heading": heading,
                    "text": std::mem::take(body),
                }));
            }
            body.clear();
        };
        for line in text.lines() {
            if line.starts_with('#') && line.chars().take_while(|c| *c == '#').count() <= 3 {
                flush(&heading, &mut body);
                heading = line.trim_start_matches('#').trim().to_owned();
            } else {
                body.push_str(line);
                body.push('\n');
            }
        }
        flush(&heading, &mut body);
    }
    units
}

fn sky_star_units() -> Vec<Value> {
    let Ok(corpus) = Corpus::load() else {
        return Vec::new();
    };
    corpus
        .facts
        .into_iter()
        .map(|fact| {
            json!({
                "kind": fact.kind,
                "feature": fact.feature,
                "constellation": fact.constellation,
                "code": fact.code,
                "relations": fact.relations,
                "text": fact.text,
            })
        })
        .collect()
}

fn measure_batch_source(source: &str, units: &[Value], params: &Params) -> Value {
    if units.is_empty() {
        return json!({"source": source, "error": "no units available"});
    }
    let mut order: Vec<usize> = (0..units.len()).collect();
    let mut rng = SeededRng::new(params.seed);
    for index in (1..order.len()).rev() {
        order.swap(index, rng.below(index as u64 + 1) as usize);
    }
    let star = |n: usize| {
        let mut item = units[order[n % units.len()]].clone();
        item["id"] = json!(format!("star_{n:06}"));
        item
    };
    let per_star: Vec<f64> = (0..units.len().min(2_000))
        .map(|n| star(n).to_string().len() as f64)
        .collect();
    let mut rows = Vec::new();
    for &size in &params.batch_sizes {
        let mut build_us = Vec::new();
        let mut validate_us = Vec::new();
        let mut bytes = 0_usize;
        for _ in 0..params.batch_repeats {
            let started = Instant::now();
            let stars: Vec<Value> = (0..size).map(&star).collect();
            let briefing = json!({"task": "star-repair", "stars": stars}).to_string();
            build_us.push(started.elapsed().as_secs_f64() * 1e6);
            bytes = briefing.len();
            let reply = json!({"results": (0..size).map(|n| json!({"id": format!("star_{n:06}"), "verdict": "keep"})).collect::<Vec<_>>()}).to_string();
            let started = Instant::now();
            let parsed: Value = serde_json::from_str(&reply).unwrap_or(Value::Null);
            let ids_ok = parsed["results"].as_array().is_some_and(|results| {
                results.len() == size
                    && results
                        .iter()
                        .enumerate()
                        .all(|(n, r)| r["id"] == format!("star_{n:06}"))
            });
            std::hint::black_box(ids_ok);
            validate_us.push(started.elapsed().as_secs_f64() * 1e6);
        }
        rows.push(json!({
            "stars_per_batch": size,
            "briefing_bytes": bytes,
            "approx_tokens_4b": bytes.div_ceil(4),
            "build_us": summary_json(&build_us),
            "validate_reply_us": summary_json(&validate_us),
        }));
    }
    json!({
        "source": source,
        "units_available": units.len(),
        "briefing_bytes_per_star": summary_json(&per_star),
        "p99_bytes_per_star": percentile(&per_star, 99.0),
        "by_batch_size": rows,
    })
}

fn star_repair_measurements(root: &Path, params: &Params) -> Value {
    let sky_stars = measure_batch_source(
        "sky-bench frozen corpus Stars (with code coordinates and relations)",
        &sky_star_units(),
        params,
    );
    let docs_md = measure_batch_source(
        "repository markdown sections (docs/ and AGENTS.md)",
        &markdown_units(root),
        params,
    );
    json!({
        "sky_corpus_stars": sky_stars,
        "docs_markdown_standin": docs_md,
        "status": "provisional: host-side assembly and validation take microseconds; the final Stars-per-round cap depends on real model prompt/context accuracy and must be confirmed in 3E/6A",
    })
}

/// Runs M5 and returns the raw annotated report.
///
/// # Errors
/// Text error when a scenario cannot be set up.
pub fn run(params: &Params, fixture: &Path, repo_root: &Path) -> Result<Value, String> {
    let iterations = calibrate_work(params.event_ms);
    let baseline = run_scenario(fixture, params, None, iterations)?;
    let baseline_p99 = baseline["event_ms"]["p99"].as_f64().unwrap_or(f64::MAX);
    let mut results = Vec::new();
    for (label, scenario) in scenarios(&params.caps_percent) {
        let mut value = run_scenario(fixture, params, Some(scenario), iterations)?;
        value["scenario"] = json!(label);
        value["priority"] = json!(format!("{:?}", scenario.priority));
        value["eco_qos"] = json!(scenario.eco);
        value["cpu_cap_percent_of_machine"] = json!(scenario.cap);
        value["event_p99_vs_baseline"] =
            json!(value["event_ms"]["p99"].as_f64().unwrap_or(0.0) / baseline_p99);
        results.push(value);
    }
    let parameters = json!({
        "background_processes": params.background_processes,
        "background_duty_pct": 100,
        "caps_percent_of_machine": params.caps_percent,
        "probe_secs": params.probe_secs,
        "warmup_ms": params.warmup_ms,
        "foreground_event_ms_target": params.event_ms,
        "foreground_period_ms": 20,
        "event_work_iterations": iterations,
        "tolerance_on_foreground_p99": params.tolerance,
        "proposal": {"bg_cap_pct": params.proposed_bg_cap_pct},
    });
    let mut report = envelope(
        "m5-background",
        params.seed,
        &parameters,
        json!({
            "baseline_no_background": baseline,
            "scenarios": results,
            "star_repair_batch": star_repair_measurements(repo_root, params),
        }),
    );
    annotate(&mut report, &std::collections::BTreeMap::new())?;
    Ok(report)
}

/// Recomputes `results.criterion_output` and `results.proposed_default` from the JSON series.
/// Proposal parameter: `--bg-cap-pct <percent>` (default `50`).
///
/// # Errors
/// Text error when the report lacks scenarios.
pub fn annotate(
    report: &mut Value,
    flags: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let saved = report["parameters"]["proposal"].clone();
    let proposed_cap: u32 = flag_or(
        flags,
        "bg-cap-pct",
        saved["bg_cap_pct"].as_u64().unwrap_or(50) as u32,
    );
    report["parameters"]["proposal"] = json!({"bg_cap_pct": proposed_cap});

    let baseline_p99 = report["results"]["baseline_no_background"]["event_ms"]["p99"]
        .as_f64()
        .unwrap_or(f64::MAX);
    let tolerance = report["parameters"]["tolerance_on_foreground_p99"]
        .as_f64()
        .unwrap_or(0.25);
    let scenarios = report["results"]["scenarios"]
        .as_array()
        .cloned()
        .filter(|arr| !arr.is_empty())
        .ok_or("m5 report has no scenarios")?;

    let summary: Vec<(String, f64, f64)> = scenarios
        .iter()
        .map(|s| {
            (
                s["scenario"].as_str().unwrap_or("").to_owned(),
                s["event_ms"]["p99"].as_f64().unwrap_or(f64::MAX),
                s["background_cpu_cores"].as_f64().unwrap_or(0.0),
            )
        })
        .collect();

    let best_overall = recommend_background(&summary, baseline_p99, tolerance);
    let best_n153_cap = recommend_n153_cap(&summary, baseline_p99, tolerance);
    let best_bn_cap = recommend_below_normal_cap(&summary, baseline_p99, tolerance);
    let differs = best_n153_cap != Some(proposed_cap);

    let find = |name: &str| scenarios.iter().find(|s| s["scenario"] == name);
    let eco_bg_pct =
        find("below_normal_eco_qos").and_then(|s| s["background_cpu_pct_of_machine"].as_f64());
    let bn_cap_row = find(&format!("below_normal_cap_{proposed_cap}"));
    let bn_cap_ratio = bn_cap_row.and_then(|s| s["event_p99_vs_baseline"].as_f64());
    let bn_cap_bg = bn_cap_row.and_then(|s| s["background_cpu_pct_of_machine"].as_f64());
    let n153_cap_row = find(&format!("below_normal_eco_qos_cap_{proposed_cap}"));
    let n153_cap_ratio = n153_cap_row.and_then(|s| s["event_p99_vs_baseline"].as_f64());
    let n153_cap_bg = n153_cap_row.and_then(|s| s["background_cpu_pct_of_machine"].as_f64());

    let fmt_opt = |v: Option<f64>| v.map_or("n/a".to_owned(), |n| format!("{n:.2}"));
    let fmt_cap = |c: Option<u32>| c.map_or("none".to_owned(), |n| format!("{n}%"));
    let max_star_ms = report["results"]["star_repair_batch"]["sky_corpus_stars"]["by_batch_size"]
        .as_array()
        .and_then(|rows| rows.last())
        .map_or(0.0, |last| {
            (last["build_us"]["p99"].as_f64().unwrap_or(0.0)
                + last["validate_reply_us"]["p99"].as_f64().unwrap_or(0.0))
                / 1000.0
        });
    let cap_why = format!(
        "on this hybrid CPU, `BelowNormal + EcoQoS` alone already caps background at {}% of machine CPU (E-cores), so caps >= 50% do not bite under EcoQoS (criterion returns {} for `below_normal_eco_qos_cap_*` and {} for `below_normal_cap_*` without EcoQoS); `{proposed_cap}%` is a project choice (`below_normal_eco_qos_cap_{proposed_cap}` measured bg {}% / fg p99 {}x base; without EcoQoS `below_normal_cap_{proposed_cap}` measured bg {}% / fg p99 {}x base) — Nathan chooses in F28-Q3 and `2A` makes it editable",
        fmt_opt(eco_bg_pct),
        fmt_cap(best_n153_cap),
        fmt_cap(best_bn_cap),
        fmt_opt(n153_cap_bg),
        fmt_opt(n153_cap_ratio),
        fmt_opt(bn_cap_bg),
        fmt_opt(bn_cap_ratio),
    );
    let cap_label = if differs {
        "design choice"
    } else {
        "criterion"
    };

    let criterion_output = json!({
        "criterion": format!("largest qualifying scenario/cap keeping foreground event p99 within {:.0}% of the no-background p99 ({baseline_p99:.2} ms)", tolerance * 100.0),
        "best_overall_scenario_max_bg_cpu": best_overall,
        "max_qualifying_n153_cap_pct": best_n153_cap,
        "max_qualifying_below_normal_no_eco_cap_pct": best_bn_cap,
        "eco_qos_bg_pct_of_machine": eco_bg_pct,
        "differs_from_proposed_cap": differs,
    });
    let proposed_default = json!({
        "background_policy": proposed(
            json!("BelowNormal + EcoQoS + shared Job Object CPU hard cap"),
            "design choice",
            "normative N153 policy; measured data show `BelowNormal` (with or without EcoQoS) is what protects foreground latency, whereas a CPU cap alone without `BelowNormal` fails the 25% tolerance",
        ),
        "background_cpu_cap_pct": proposed(json!(proposed_cap), cap_label, cap_why),
        "star_repair_batch_max_stars": proposed(
            json!("provisional (confirm in 3E/6A)"),
            "design choice",
            format!("host briefing assembly + reply validation cost {max_star_ms:.2} ms p99 at 200 Sky corpus Stars (measured) and are not the bottleneck; final cap depends on model context accuracy"),
        ),
    });

    report["results"]["criterion_output"] = criterion_output;
    report["results"]["proposed_default"] = proposed_default;
    if let Some(obj) = report["results"].as_object_mut() {
        obj.remove("recommended_background_scenario");
        obj.remove("recommended_n153_default_cpu_cap_percent");
    }
    Ok(())
}

/// Markdown summary of a report; every number comes from the JSON.
#[must_use]
pub fn markdown(report: &Value, date: &str) -> String {
    let f = |value: &Value| value.as_f64().map_or("-".to_owned(), |v| format!("{v:.2}"));
    let results = &report["results"];
    let mut rows = vec![vec![
        "no background".to_owned(),
        "-".to_owned(),
        "-".to_owned(),
        f(&results["baseline_no_background"]["event_ms"]["p50"]),
        f(&results["baseline_no_background"]["event_ms"]["p99"]),
        "1.00".to_owned(),
        f(&results["baseline_no_background"]["wake_lateness_ms"]["p99"]),
    ]];
    for scenario in results["scenarios"].as_array().into_iter().flatten() {
        rows.push(vec![
            scenario["scenario"].as_str().unwrap_or("").to_owned(),
            f(&scenario["background_cpu_cores"]),
            format!("{}%", f(&scenario["background_cpu_pct_of_machine"])),
            f(&scenario["event_ms"]["p50"]),
            f(&scenario["event_ms"]["p99"]),
            f(&scenario["event_p99_vs_baseline"]),
            f(&scenario["wake_lateness_ms"]["p99"]),
        ]);
    }
    let star = &results["star_repair_batch"];
    let sky = &star["sky_corpus_stars"];
    let docs = &star["docs_markdown_standin"];
    let mut star_rows = Vec::new();
    for (src, block) in [("sky_stars", sky), ("docs_md", docs)] {
        for row in block["by_batch_size"].as_array().into_iter().flatten() {
            star_rows.push(vec![
                src.to_owned(),
                row["stars_per_batch"].to_string(),
                row["briefing_bytes"].to_string(),
                row["approx_tokens_4b"].to_string(),
                f(&row["build_us"]["p99"]),
                f(&row["validate_reply_us"]["p99"]),
            ]);
        }
    }
    let crit = &results["criterion_output"];
    let eco_bg = crit["eco_qos_bg_pct_of_machine"]
        .as_f64()
        .map_or("E-core share".to_owned(), |pct| format!("{pct:.1}%"));
    let diff_note = if crit["differs_from_proposed_cap"] == true {
        format!(
            "The criterion output and the proposed cap **differ**: on this hybrid CPU, `EcoQoS` \
             already limits background to the E-cores ({eco_bg}), so higher caps do not bite; the \
             proposed default cap is a labelled `design choice`.\n"
        )
    } else {
        "The criterion output and the proposed cap coincide.\n".to_owned()
    };
    format!(
        "# F28 0B · M5 background priority, EcoQoS, CPU cap and star-repair batch ({date})\n\n\
         Covers N153 and N154. Raw data: `f28-0b-m5-background-{date}.json`. Every number in this \
         file is read from that JSON by `f28_bench` (`--render-only` regenerates it).\n\n\
         ## Criterion output (what the harness criterion returns)\n\n\
         Criterion: {}.\n\n\
         - Best overall scenario by background throughput: **`{}`**\n\
         - Max qualifying N153 cap (`below_normal_eco_qos_cap_*`): **{}%**\n\
         - Max qualifying non-EcoQoS cap (`below_normal_cap_*`, non-hybrid proxy): **{}%**\n\n\
         ## Proposed defaults (what 0B proposes to `2A`/`3E`; Nathan approves, `F28-Q3`)\n\n\
         Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written \
         in the report; `design choice` = project decision with no series behind it.\n\n{}\n{diff_note}\n\
         ## Foreground impact ({} background processes at 100% duty)\n\n{}\n\
         ## `star-repair` batch cost (no model; provisional until `3E`/`6A`)\n\n\
         Per-Star bytes: Sky corpus Stars p50 = {} B / p99 = {} B; repo markdown sections p50 = \
         {} B / p99 = {} B.\n\n{}\n\
         ## Limits of the measurement\n\n\
         - The foreground is a synthetic event (2 ms CPU unit every 20 ms), not GPUI paint/GPU; \
         it isolates scheduler contention and wake-up lateness.\n\
         - Caps are percent of total logical CPUs, as `JOBOBJECT_CPU_RATE_CONTROL_INFORMATION` \
         defines; `2A` should apply `JOB_OBJECT_LIMIT_PRIORITY_CLASS` on the Job Object so \
         descendants inherit `BelowNormal`.\n\
         - This machine uses a hybrid P/E-core CPU (Intel Core Ultra 7 258V): `below_normal_cap_*` \
         without `EcoQoS` approximates a non-hybrid CPU, though thread scheduling still runs on \
         hybrid silicon.\n\
         - Without a real model call, `star-repair` batch size remains provisional until `3E`/`6A`.\n",
        crit["criterion"].as_str().unwrap_or(""),
        fmt_value(&crit["best_overall_scenario_max_bg_cpu"]),
        fmt_value(&crit["max_qualifying_n153_cap_pct"]),
        fmt_value(&crit["max_qualifying_below_normal_no_eco_cap_pct"]),
        proposed_block(report),
        report["parameters"]["background_processes"],
        table(
            &[
                "scenario",
                "bg cores",
                "bg % machine",
                "event p50 ms",
                "event p99 ms",
                "p99 vs base",
                "wake late p99 ms"
            ],
            &rows
        ),
        f(&sky["briefing_bytes_per_star"]["p50"]),
        f(&sky["briefing_bytes_per_star"]["p99"]),
        f(&docs["briefing_bytes_per_star"]["p50"]),
        f(&docs["briefing_bytes_per_star"]["p99"]),
        table(
            &[
                "source",
                "stars/batch",
                "briefing B",
                "~tokens (B/4)",
                "build p99 µs",
                "validate p99 µs"
            ],
            &star_rows
        ),
    )
}

#[cfg(test)]
mod f28_bench_m5_tests {
    use super::*;

    #[test]
    fn f28_bench_m5_recommendation_covers_n153_below_normal_cap_and_none_qualifies() {
        let results = vec![
            ("normal".to_owned(), 9.0, 7.9),
            ("below_normal".to_owned(), 2.4, 7.5),
            ("below_normal_cap_25".to_owned(), 2.1, 2.0),
            ("below_normal_cap_50".to_owned(), 2.3, 4.0),
            ("below_normal_cap_75".to_owned(), 3.8, 5.8),
            ("below_normal_eco_qos_cap_25".to_owned(), 2.1, 2.0),
            ("below_normal_eco_qos_cap_50".to_owned(), 2.3, 3.5),
            ("below_normal_eco_qos_cap_75".to_owned(), 2.4, 3.5),
        ];
        assert_eq!(
            recommend_background(&results, 2.0, 0.25),
            Some("below_normal".to_owned())
        );
        assert_eq!(recommend_n153_cap(&results, 2.0, 0.25), Some(75));
        assert_eq!(recommend_below_normal_cap(&results, 2.0, 0.25), Some(50));
        // When no scenario qualifies (tight tolerance), all three return None.
        assert_eq!(recommend_background(&results, 2.0, 0.0), None);
        assert_eq!(recommend_n153_cap(&results, 2.0, 0.0), None);
        assert_eq!(recommend_below_normal_cap(&results, 2.0, 0.0), None);
        assert_eq!(recommend_background(&[], 2.0, 0.25), None);
    }

    #[test]
    fn f28_bench_m5_the_scenario_list_has_three_cap_variants_per_cap() {
        let list = scenarios(&[25, 50]);
        assert_eq!(list.len(), 4 + 3 * 2);
        assert!(
            list.iter()
                .any(|(l, s)| l == "normal_cap_25" && s.cap == Some(25) && !s.eco)
        );
        assert!(list.iter().any(|(l, s)| {
            l == "below_normal_cap_50"
                && s.priority == Priority::BelowNormal
                && !s.eco
                && s.cap == Some(50)
        }));
        assert!(list.iter().any(|(l, s)| {
            l == "below_normal_eco_qos_cap_50"
                && s.priority == Priority::BelowNormal
                && s.eco
                && s.cap == Some(50)
        }));
    }

    #[test]
    fn f28_bench_m5_star_batches_are_deterministic_and_scale_with_size() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let params = Params {
            batch_sizes: vec![1, 10],
            batch_repeats: 3,
            ..Params::default()
        };
        let first = star_repair_measurements(&root, &params);
        let second = star_repair_measurements(&root, &params);
        let bytes = |v: &Value, key: &str, i: usize| {
            v[key]["by_batch_size"][i]["briefing_bytes"]
                .as_u64()
                .unwrap_or(0)
        };
        assert_eq!(
            bytes(&first, "sky_corpus_stars", 1),
            bytes(&second, "sky_corpus_stars", 1)
        );
        assert!(bytes(&first, "sky_corpus_stars", 1) > bytes(&first, "sky_corpus_stars", 0));
        assert!(
            bytes(&first, "docs_markdown_standin", 1) > bytes(&first, "docs_markdown_standin", 0)
        );
        assert_eq!(
            first["status"]
                .as_str()
                .map(|s| s.starts_with("provisional")),
            Some(true)
        );
    }
}
