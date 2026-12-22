//! Runner of the Feature 28 sublayer 0B measurements (`quality/f28-0b-*`).
//!
//! ```text
//! f28_bench <m1|m1b|m2|m3|m4|m5> [--smoke] [--out dir] [--date YYYY-MM-DD] [--seed N]
//!           [--scratch dir] [--reuse-part-a <m4.json>] [measurement & proposal flags]
//! f28_bench --render-only <report.json> [--out dir] [--date YYYY-MM-DD] [proposal flags]
//! f28_bench baseline [--dir quality] [--date YYYY-MM-DD]
//! f28_bench crash-child --db <file> --journal <mode> --txn-rows <n>   (internal, M1)
//! ```
//!
//! Needs `cli_fixture` (and `ikore-mcp` for M2) next to this executable. No provider, no
//! network, no keyring.
#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command-line runner reports on the console"
)]

use std::process::ExitCode;

#[cfg(windows)]
mod windows_runner {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;

    use ikore_test_support::f28_bench::{
        annotate, baseline, check_labels, m1_database as m1, m1b_wal_lifecycle as m1b,
        m2_cli_ceiling as m2, m3_resource_cost as m3, m4_bridge_queues as m4, m5_background as m5,
        parse_flags, parse_list, probe, render, report_stem, today, write_report,
    };
    use serde_json::Value;

    fn number<T: std::str::FromStr>(flags: &BTreeMap<String, String>, key: &str, default: T) -> T {
        flags
            .get(key)
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }

    fn list<T: std::str::FromStr>(
        flags: &BTreeMap<String, String>,
        key: &str,
        default: Vec<T>,
    ) -> Vec<T> {
        flags.get(key).map_or(default, |v| parse_list(v))
    }

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn extract_date_from_path(path: &Path) -> Option<String> {
        let stem = path.file_stem()?.to_str()?;
        let tail = stem.get(stem.len().checked_sub(10)?..)?;
        let bytes = tail.as_bytes();
        if bytes.len() == 10
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes
                .iter()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
        {
            Some(tail.to_owned())
        } else {
            None
        }
    }

    fn run_render_only(
        json_path: &Path,
        flags: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        let raw = std::fs::read_to_string(json_path)
            .map_err(|e| format!("cannot read {}: {e}", json_path.display()))?;
        let mut report: Value = serde_json::from_str(&raw)
            .map_err(|e| format!("invalid JSON in {}: {e}", json_path.display()))?;
        annotate(&mut report, flags)?;
        check_labels(&report)?;
        let measurement = report["measurement"]
            .as_str()
            .ok_or("missing measurement field in JSON")?;
        let stem = report_stem(measurement)
            .ok_or_else(|| format!("unknown measurement `{measurement}`"))?;
        let date = flags
            .get("date")
            .cloned()
            .or_else(|| extract_date_from_path(json_path))
            .unwrap_or_else(today);
        let out = flags.get("out").map_or_else(
            || {
                json_path
                    .parent()
                    .unwrap_or_else(|| Path::new("quality"))
                    .to_path_buf()
            },
            PathBuf::from,
        );
        let markdown = render(&report, &date)?;
        let (written_json, written_md) = write_report(&out, stem, &date, &report, &markdown)?;
        Ok(format!(
            "{}\n{}",
            written_json.display(),
            written_md.display()
        ))
    }

    fn run_baseline(flags: &BTreeMap<String, String>) -> Result<String, String> {
        let dir = PathBuf::from(
            flags
                .get("dir")
                .or_else(|| flags.get("out"))
                .map_or("quality", String::as_str),
        );
        let date = flags.get("date").cloned().unwrap_or_else(today);
        let bundle = baseline::Bundle::load(&dir, &date)?;
        let markdown = baseline::render(&bundle, &date);
        let md_path = dir.join(format!("f28-0b-baseline-{date}.md"));
        std::fs::write(&md_path, markdown).map_err(|e| e.to_string())?;
        Ok(md_path.display().to_string())
    }

    fn run_measurement(
        name: &str,
        flags: &BTreeMap<String, String>,
    ) -> Result<(Value, String), String> {
        let smoke = flags.contains_key("smoke");
        let date = flags.get("date").cloned().unwrap_or_else(today);
        let scratch = flags.get("scratch").map_or_else(
            || repo_root().join("target").join("f28-scratch").join(name),
            PathBuf::from,
        );
        let _ = std::fs::remove_dir_all(&scratch);
        let fixture = || probe::sibling_binary("cli_fixture");
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut report = match name {
            "m1" => {
                let mut p = m1::Params::default();
                if smoke {
                    p.mixes = vec![m1::Mix {
                        label: "2_1w1r",
                        writers: 1,
                        readers: 1,
                    }];
                    p.rounds = 1;
                    p.duration_secs = 1;
                    p.db_mb = 1;
                    p.crash_db_mb = 1;
                    p.crash_trials = 2;
                    p.crash_txn_rows = 5;
                }
                p.rounds = number(flags, "rounds", p.rounds);
                p.duration_secs = number(flags, "seconds", p.duration_secs);
                p.db_mb = number(flags, "db-mb", p.db_mb);
                p.crash_db_mb = number(flags, "crash-db-mb", p.crash_db_mb);
                p.crash_trials = number(flags, "crash-trials", p.crash_trials);
                p.seed = number(flags, "seed", p.seed);
                m1::run(&p, &exe, &scratch)?
            }
            "m1b" => {
                let mut p = m1b::Params::default();
                if smoke {
                    p.wal_variants = vec![
                        m1b::WalVariant::ALL[2], // wal_sync_full_limit64
                        m1b::WalVariant::ALL[3], // wal_sync_normal_limit64
                    ];
                    p.breakdown_mixes = vec![
                        m1::Mix {
                            label: "1_0w1r_read_only",
                            writers: 0,
                            readers: 1,
                        },
                        m1::Mix {
                            label: "4_2w2r",
                            writers: 2,
                            readers: 2,
                        },
                    ];
                    p.open_per_call_mixes = vec![m1::Mix {
                        label: "4_2w2r",
                        writers: 2,
                        readers: 2,
                    }];
                    p.paced_mix = m1::Mix {
                        label: "4_2w2r_paced_50ms",
                        writers: 2,
                        readers: 2,
                    };
                    p.rounds = 1;
                    p.duration_secs = 1;
                    p.db_mb = 1;
                }
                p.rounds = number(flags, "rounds", p.rounds);
                p.duration_secs = number(flags, "seconds", p.duration_secs);
                p.db_mb = number(flags, "db-mb", p.db_mb);
                p.seed = number(flags, "seed", p.seed);
                m1b::run(&p, &scratch)?
            }
            "m2" => {
                let mut p = m2::Params::default();
                if smoke {
                    p.levels = vec![1, 2];
                    p.profiles = vec![m2::Profile {
                        label: "smoke".into(),
                        rss_mb: 8,
                        duty_pct: 0,
                    }];
                    p.level_secs = 2;
                    p.db_mb = 1;
                }
                p.levels = list(flags, "levels", p.levels);
                p.level_secs = number(flags, "seconds", p.level_secs);
                p.seed = number(flags, "seed", p.seed);
                m2::run(&p, &fixture()?, &scratch)?
            }
            "m3" => {
                let mut p = m3::Params::default();
                if smoke {
                    p.processes = vec![1, 2];
                    p.intervals_ms = vec![250, 1_000];
                    p.burst_samples = 100;
                    p.min_burst_ms = 50;
                    p.paced_seconds = 1;
                    p.rss_mb = 4;
                }
                p.processes = list(flags, "processes", p.processes);
                p.burst_samples = number(flags, "burst", p.burst_samples);
                p.min_burst_ms = number(flags, "min-burst-ms", p.min_burst_ms);
                p.light_interval_ms = number(flags, "light-interval-ms", p.light_interval_ms);
                p.detailed_interval_ms =
                    number(flags, "detailed-interval-ms", p.detailed_interval_ms);
                p.seed = number(flags, "seed", p.seed);
                m3::run(&p, &fixture()?)?
            }
            "m4" => {
                let mut p = m4::Params::default();
                if smoke {
                    p.clients = vec![2];
                    p.windows = vec![1, 8];
                    p.search_limits = vec![2];
                    p.client_window = 4;
                    p.paces = vec![m4::PaceProfile {
                        label: "closed_loop_2ms".into(),
                        think_ms: 2.0,
                        separate_configs: vec![(1, 0), (1, 4)],
                    }];
                    p.journal_modes = vec![m1::Mode::RollbackDelete, m1::Mode::WalNormal];
                    p.rounds = 1;
                    p.cell_secs = 1;
                    p.db_mb = 1;
                }
                p.rounds = number(flags, "rounds", p.rounds);
                p.cell_secs = number(flags, "seconds", p.cell_secs);
                p.seed = number(flags, "seed", p.seed);
                let reused = if let Some(path) = flags.get("reuse-part-a") {
                    let text = std::fs::read_to_string(path)
                        .map_err(|e| format!("cannot read --reuse-part-a {path}: {e}"))?;
                    let prev: Value = serde_json::from_str(&text)
                        .map_err(|e| format!("invalid JSON {path}: {e}"))?;
                    let arr = prev["results"]["search_real_listener"]
                        .as_array()
                        .cloned()
                        .ok_or("missing results.search_real_listener in --reuse-part-a JSON")?;
                    Some(arr)
                } else {
                    None
                };
                m4::run(&p, &scratch, reused)?
            }
            "m5" => {
                let mut p = m5::Params::default();
                if smoke {
                    p.background_processes = 2;
                    p.caps_percent = vec![50];
                    p.repetitions = 2;
                    p.probe_secs = 1;
                    p.warmup_ms = 50;
                    p.external_cpu_sample_ms = 50;
                    p.batch_sizes = vec![1, 5];
                    p.batch_repeats = 3;
                }
                p.repetitions = number(flags, "reps", p.repetitions);
                p.probe_secs = number(flags, "seconds", p.probe_secs);
                p.proposed_bg_cap_pct = number(flags, "bg-cap-pct", p.proposed_bg_cap_pct);
                p.seed = number(flags, "seed", p.seed);
                if let Some(raw) = flags.get("scenarios") {
                    p.scenario_filter = Some(
                        raw.split(',')
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect(),
                    );
                }
                m5::run(&p, &fixture()?, &repo_root())?
            }
            other => return Err(format!("unknown measurement {other}")),
        };
        annotate(&mut report, flags)?;
        check_labels(&report)?;
        let markdown = render(&report, &date)?;
        Ok((report, markdown))
    }

    /// One step of the Claude series: `probe`, `forge`, `bb1`, `redo` or `status`.
    /// `forge` and `bb1` run one cell and stop.
    fn run_live_claude(
        action: Option<&str>,
        flags: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        use ikore_test_support::f28_bench::forge::Mode;
        use ikore_test_support::f28_bench::live_claude as claude;

        let repo_root = repo_root();
        let default_state = repo_root.join("target").join("f28-live-bench");
        let state_dir = flags
            .get("state-dir")
            .map_or_else(|| default_state.clone(), PathBuf::from);
        let mode = if flags.contains_key("rehearsal") {
            Mode::Rehearsal
        } else {
            Mode::Measured
        };
        if mode == Mode::Rehearsal && (state_dir == default_state || !flags.contains_key("claude"))
        {
            return Err("A rehearsal needs its own --state-dir and a --claude fixture.".into());
        }
        if mode == Mode::Measured && flags.contains_key("claude") {
            return Err("A measured run uses the installed claude.".into());
        }
        let explicit_candidate = flags.contains_key("candidate");
        let candidate = match flags.get("candidate") {
            Some(candidate) => candidate.clone(),
            None => {
                let head = std::process::Command::new("git")
                    .args(["rev-parse", "HEAD"])
                    .current_dir(&repo_root)
                    .output()
                    .map_err(|e| e.to_string())?;
                String::from_utf8_lossy(&head.stdout).trim().to_owned()
            }
        };
        if action == Some("status") {
            return serde_json::to_string_pretty(&claude::status(&state_dir, &candidate))
                .map_err(|e| e.to_string());
        }
        let run = claude::ClaudeRun {
            repo_root,
            state_dir,
            candidate,
            wrapper: std::env::current_exe().map_err(|e| e.to_string())?,
            claude: match flags.get("claude") {
                Some(path) => PathBuf::from(path),
                None => claude::find_real_claude()?,
            },
            mode,
            explicit_candidate,
        };
        match action {
            Some("probe") => claude::probe(&run).map(|value| value.to_string()),
            Some("forge") => {
                let ledger =
                    claude::run_forge_cell(&run, flags.get("only").map_or("", String::as_str))?;
                Ok(format!(
                    "stopped={:?} missing={:?}",
                    ledger.stopped,
                    ledger.missing()
                ))
            }
            Some("bb1") => {
                let ledger = claude::run_bb1_cell(&run)?;
                Ok(format!(
                    "stopped={:?} missing={:?}",
                    ledger.stopped,
                    ledger.missing()
                ))
            }
            Some("redo") => {
                let (Some(cell), Some(reason)) = (flags.get("cell"), flags.get("reason")) else {
                    return Err("redo needs --cell and --reason.".into());
                };
                claude::redo(&run, cell, reason).map(|()| format!("{cell} is pending again."))
            }
            _ => Err("usage: f28_bench live-claude <probe|forge|bb1|redo|status>".into()),
        }
    }

    pub(super) fn run() -> ExitCode {
        match std::env::current_exe()
            .ok()
            .and_then(|p| {
                p.file_stem()
                    .map(|s| s.to_string_lossy().to_ascii_lowercase())
            })
            .as_deref()
        {
            Some("codex") => return ikore_test_support::f28_bench::live_codex::run_codex_shim(),
            Some("claude") => return ikore_test_support::f28_bench::claude_shim::run_claude_shim(),
            _ => {}
        }
        let args: Vec<String> = std::env::args().skip(1).collect();
        let Some(first) = args.first().cloned() else {
            eprintln!(
                "usage: f28_bench <m1|m1b|m2|m3|m4|m5|baseline|--render-only <json>> [options]"
            );
            return ExitCode::from(2);
        };
        if first == "--render-only" {
            let Some(json_path) = args.get(1) else {
                eprintln!("--render-only requires a JSON path");
                return ExitCode::from(2);
            };
            let flags = parse_flags(&args[2..]);
            return match run_render_only(Path::new(json_path), &flags) {
                Ok(out) => {
                    println!("{out}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("--render-only failed: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        let flags = parse_flags(&args[1..]);
        if first == "m4-host" {
            let out = flags
                .get("out")
                .map(PathBuf::from)
                .unwrap_or_else(|| repo_root().join("quality"));
            let date = flags.get("date").cloned().unwrap_or_else(today);
            let path = out.join(format!("f28-1b-m4-host-{date}.json"));
            return match m4::measure_host(&path) {
                Ok(()) => {
                    println!("{}", path.display());
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("M4 host failed: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        if first == "live-bb1" {
            let state_dir = flags
                .get("state-dir")
                .map(PathBuf::from)
                .unwrap_or_else(|| repo_root().join("target").join("f28-live-bench"));
            let max_cells = flags.get("max-cells").and_then(|v| v.parse::<usize>().ok());
            return match ikore_test_support::f28_bench::live_codex::run_live_bb1(
                &repo_root(),
                &state_dir,
                max_cells,
            ) {
                Ok((ledger, ledger_path)) => {
                    println!(
                        "live-bb1 finished: ledger={} stopped={:?} missing={:?}",
                        ledger_path.display(),
                        ledger.stopped,
                        ledger.missing()
                    );
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("live-bb1 failed: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        if first == "live-forge" {
            let state_dir = flags
                .get("state-dir")
                .map(PathBuf::from)
                .unwrap_or_else(|| repo_root().join("target").join("f28-live-bench"));
            let max_cells = flags.get("max-cells").and_then(|v| v.parse::<usize>().ok());
            return match ikore_test_support::f28_bench::live_forge::run_live_forge(
                &repo_root(),
                &state_dir,
                max_cells,
            ) {
                Ok((ledger, ledger_path)) => {
                    println!(
                        "live-forge finished: ledger={} stopped={:?} missing={:?}",
                        ledger_path.display(),
                        ledger.stopped,
                        ledger.missing()
                    );
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("live-forge failed: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        if first == "live-claude" {
            return match run_live_claude(args.get(1).map(String::as_str), &flags) {
                Ok(out) => {
                    println!("{out}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("live-claude failed: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        if first == "live-q49" {
            let state_dir = flags
                .get("state-dir")
                .map(PathBuf::from)
                .unwrap_or_else(|| repo_root().join("target").join("f28-live-bench"));
            return match ikore_test_support::f28_bench::live_codex::run_live_q49(&state_dir) {
                Ok((ledger, ledger_path)) => {
                    println!(
                        "live-q49 finished: ledger={} stopped={:?} missing={:?}",
                        ledger_path.display(),
                        ledger.stopped,
                        ledger.missing()
                    );
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("live-q49 failed: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        if first == "baseline" {
            return match run_baseline(&flags) {
                Ok(path) => {
                    println!("{path}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("baseline failed: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        if first == "crash-child" {
            let (Some(db), Some(mode)) = (
                flags.get("db"),
                flags.get("journal").and_then(|l| m1::Mode::from_label(l)),
            ) else {
                eprintln!("crash-child needs --db and --journal");
                return ExitCode::from(2);
            };
            return match m1::crash_child(Path::new(db), mode, number(&flags, "txn-rows", 40)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            };
        }
        let out = PathBuf::from(flags.get("out").map_or("quality", String::as_str));
        let date = flags.get("date").cloned().unwrap_or_else(today);
        match run_measurement(&first, &flags) {
            Ok((report, markdown)) => {
                let Some(file_name) = report_stem(&first) else {
                    eprintln!("unknown measurement {first}");
                    return ExitCode::FAILURE;
                };
                match write_report(&out, file_name, &date, &report, &markdown) {
                    Ok((json_path, md_path)) => {
                        println!("{}\n{}", json_path.display(), md_path.display());
                        ExitCode::SUCCESS
                    }
                    Err(error) => {
                        eprintln!("cannot write the report: {error}");
                        ExitCode::FAILURE
                    }
                }
            }
            Err(error) => {
                eprintln!("{first} failed: {error}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(windows)]
fn main() -> ExitCode {
    windows_runner::run()
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("f28_bench is a Windows-only benchmark runner");
    ExitCode::FAILURE
}
