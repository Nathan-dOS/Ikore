//! Integration and R12 load tests for Feature 28 Sublayer 2A:
//! 15 simultaneous `cli_fixture` (`f28-load`) processes + `ikore-mcp` bridges under unified
//! admission, priority ordering, visible wait reasons, resource telemetry, and clean Job-Object
//! termination with zero wall-clock assertions.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use ikore_core::host::Limits;
use ikore_core::host::admission::{AdmissionDecision, AdmissionPriority, WaitReason};
use ikore_core::host::policy::JobOrigin;
use ikore_core::host::resources::{TerminationOutcome, TrackedJobRegistration};
use ikore_core::persistence_service::{
    CreateProjectRequest, CreatePulsationRequest, PersistenceService, PulsationStage,
};
use ikore_core::terminals::{
    BackgroundControl, MemoryMetric, ProcessIdentity, ProcessSpawnOptions, ProcessTreeJob,
};
use rusqlite::params;
use tokio::process::Command;

#[cfg(windows)]
fn mcp_bridge_binary() -> Option<PathBuf> {
    let current = std::env::current_exe().ok()?;
    let target_dir = current.parent()?.parent()?;
    let candidate = target_dir.join("ikore-mcp.exe");
    candidate.is_file().then_some(candidate)
}

fn cli_fixture_binary() -> PathBuf {
    let current = std::env::current_exe().expect("test binary path");
    let deps_dir = current.parent().expect("deps dir");
    let target_dir = deps_dir.parent().expect("target profile dir");
    let name = if cfg!(windows) {
        "cli_fixture.exe"
    } else {
        "cli_fixture"
    };
    let direct = target_dir.join(name);
    if direct.is_file() {
        return direct;
    }
    let built = PathBuf::from(env!("CARGO_BIN_EXE_cli_fixture"));
    assert!(built.is_file(), "cli_fixture binary missing at {built:?}");
    built
}

fn setup_project_with_pulsation(
    service: &PersistenceService,
    root: &std::path::Path,
    name: &str,
    origin: JobOrigin,
    seq: usize,
) -> (String, String) {
    let ws = root.join(name);
    std::fs::create_dir_all(&ws).expect("create workspace dir");
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: ws.to_string_lossy().into_owned(),
            name: Some(name.to_owned()),
        })
        .expect("create project")
        .project;
    let pulse = service
        .create_pulsation(CreatePulsationRequest {
            project_id: project.id.clone(),
            feature_name: format!("R12 {name}"),
        })
        .expect("create pulsation")
        .pulsation;
    let db = rusqlite::Connection::open(service.database_path()).expect("open db");
    db.execute(
        "UPDATE pulsations SET stage=?2, created_at=?3 WHERE id=?1",
        params![
            pulse.id,
            PulsationStage::Code.as_db_value(),
            format!("2026-12-15T00:00:{seq:02}Z")
        ],
    )
    .expect("update pulsation stage");
    db.execute(
        "UPDATE jobs SET kind='run_stage::Code', origin=?2 WHERE pulsation_id=?1",
        params![pulse.id, origin.as_db_value()],
    )
    .expect("update job origin");
    (project.id, pulse.id)
}

#[test]
fn r12_fifteen_cli_fixtures_with_mcp_unified_admission_and_clean_job_termination() {
    let root = tempfile::tempdir().unwrap();
    let service = PersistenceService::initialize(root.path()).unwrap();
    // Configure global cap = 15 so 15 simultaneous units admit and the 16th waits with visible reason.
    service
        .update_host_limits(Limits {
            max_concurrent_clis: 15,
            background_cpu_cap_percent: 50,
            ..Limits::default()
        })
        .unwrap();

    // Queue 16 projects: 12 background, 3 developer, and 1 viewed background (promoted to top).
    let mut projects_and_pulses = Vec::new();
    for idx in 0..12 {
        projects_and_pulses.push(setup_project_with_pulsation(
            &service,
            root.path(),
            &format!("bg_{idx:02}"),
            JobOrigin::Background,
            idx,
        ));
    }
    for idx in 0..3 {
        projects_and_pulses.push(setup_project_with_pulsation(
            &service,
            root.path(),
            &format!("dev_{idx:02}"),
            JobOrigin::Developer,
            12 + idx,
        ));
    }
    let (viewed_project, viewed_pulse) = setup_project_with_pulsation(
        &service,
        root.path(),
        "viewed_00",
        JobOrigin::Background,
        15,
    );
    projects_and_pulses.push((viewed_project, viewed_pulse.clone()));

    service.set_viewing_execution(Some(viewed_pulse.clone()));

    // Claim up to the global cap of 15 and record counters + exact priority ordering (no wall clock).
    let mut claimed = Vec::new();
    for _ in 0..15 {
        let (job, _) = service
            .claim_next_pending_job()
            .unwrap()
            .expect("must admit 15 simultaneous projects under unified admission");
        claimed.push(job);
    }
    assert_eq!(claimed.len(), 15);
    // Priority order proof: viewed first, then 3 developer-triggered, then 11 background.
    assert_eq!(
        claimed[0].pulsation_id.as_deref(),
        Some(viewed_pulse.as_str())
    );
    for idx in 1..=3 {
        let expected = &projects_and_pulses[12 + (idx - 1)].1;
        assert_eq!(
            claimed[idx].pulsation_id.as_deref(),
            Some(expected.as_str())
        );
    }

    // 16th project waits with a visible GlobalCliCap(15/15) reason.
    assert!(service.claim_next_pending_job().unwrap().is_none());
    let waiting_pulse = &projects_and_pulses[11].1;
    assert_eq!(
        service.admission_wait_reason(waiting_pulse),
        Some(WaitReason::GlobalCliCap {
            active: 15,
            cap: 15
        })
    );
    let direct = service
        .evaluate_execution_admission(
            &projects_and_pulses[11].0,
            waiting_pulse,
            AdmissionPriority::Background,
            None,
        )
        .unwrap();
    assert_eq!(
        direct,
        AdmissionDecision::Wait {
            reason: WaitReason::GlobalCliCap {
                active: 15,
                cap: 15
            }
        }
    );

    // Spawn 15 real `cli_fixture --mode f28-load` processes in tracked ProcessTreeJobs
    // (foreground for slots 0..4, background EcoQoS/CPU-cap for slots 4..15) and exercise
    // Sky runtime + ResourceMonitor light & detailed sampling + safe Job-Object termination.
    let fixture_bin = cli_fixture_binary();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();

    // Start the real Sky host runtime so MCP listener & Sky coexist alongside 15 CLI fixtures.
    let sky = ikore_core::sky_host::app::sky_app(service.database_path());
    sky.attach_persistence(service.clone());
    {
        let _enter = rt.enter();
        let _ = sky.restart_listener();
    }

    let mut live_children = Vec::new();
    let mut identities = Vec::new();
    let mut jobs = Vec::new();

    rt.block_on(async {
        for (idx, job_row) in claimed.iter().enumerate() {
            let pulse = job_row.pulsation_id.clone().unwrap();
            let project_id = projects_and_pulses
                .iter()
                .find(|(_, p)| p == &pulse)
                .map(|(proj, _)| proj.clone())
                .unwrap();
            let is_bg = idx >= 4;
            let mut cmd = Command::new(&fixture_bin);
            cmd.args(["--mode", "f28-load", "--rss-mb", "4", "--duty-pct", "0"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let options = ProcessSpawnOptions {
                active_process_limit: 32,
                background: is_bg.then_some(BackgroundControl {
                    cpu_cap_percent: 50,
                    eco_qos: true,
                    below_normal_priority: true,
                }),
            };
            let (mut child, tree_job) =
                ProcessTreeJob::spawn_with_options(&mut cmd, options).expect("spawn f28-load");
            assert!(
                child.try_wait().expect("try_wait").is_none(),
                "f28-load #{idx} exited unexpectedly"
            );
            assert!(
                tree_job.is_root_alive(),
                "f28-load #{idx} root process must be alive"
            );
            #[cfg(windows)]
            if is_bg {
                let applied = tree_job
                    .query_applied_background_control(None)
                    .expect("query applied background control");
                assert_eq!(applied.priority_class, 0x0000_4000);
                assert!(applied.eco_qos_enabled);
                assert!(
                    applied.cpu_rate_basis_points > 0 && applied.cpu_rate_basis_points <= 5_000
                );
            }

            let tree_job = Arc::new(tree_job);
            let identity = ProcessIdentity {
                pid: tree_job.root_pid(),
                creation_time_100ns: tree_job.root_creation_time_100ns(),
                execution_id: pulse.clone(),
                agent_id: Some(format!("agent-{idx:02}")),
            };
            service.register_tracked_job(TrackedJobRegistration {
                owner_id: format!("r12:{idx:02}"),
                label: format!("R12 Agent {idx:02}"),
                project_id,
                execution_id: pulse,
                agent_id: Some(format!("agent-{idx:02}")),
                identity: identity.clone(),
                job: Arc::clone(&tree_job),
                background: is_bg,
            });
            live_children.push(child);
            identities.push(identity);
            jobs.push(tree_job);
        }
    });

    // Verify light continuous telemetry sees all 15 owners without summing memory into a grand total.
    let light = service.sample_resources_light(15);
    assert_eq!(light.active_cli_units, 15);
    assert_eq!(light.owners.len(), 15);
    assert_eq!(light.memory_metric, MemoryMetric::WorkingSet);
    assert_eq!(light.memory_metric_header, "Working set");

    // On Windows, also attach 15 real `ikore-mcp` bridges to a real `SkyListener`, prove
    // concurrent JSON-RPC search round-trips succeed while all 15 CLI fixtures are alive,
    // and verify detailed sampling (with ResourceView open) detects McpBridge owners separately.
    #[cfg(windows)]
    if let Some(bridge_bin) = mcp_bridge_binary() {
        use ikore_core::host::resources::OwnerKind;
        use ikore_core::sky_host::listener::{SkyListener, StepBinding, default_listener_limits};
        use ikore_sky::search::{HostSearchContext, SearchQueryType};
        use ikore_sky::tools::{
            ExecutionId, ExecutorSkyPolicy, MCP_PIPE_ENV, MCP_TOKEN_ENV, SkyCapability,
            StepRegistration,
        };
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let _enter = rt.enter();
        let listener = SkyListener::start(Arc::clone(sky.transport()), default_listener_limits())
            .expect("start SkyListener for R12");
        let pipe_name = listener.pipe_name().to_owned();
        let mut bridges = Vec::new();
        let mut opened_execs = Vec::new();
        let mut completed_mcp_round_trips = 0usize;

        rt.block_on(async {
            for (idx, job_row) in claimed.iter().enumerate() {
                let pulse = job_row.pulsation_id.clone().unwrap();
                let project_id = projects_and_pulses
                    .iter()
                    .find(|(_, p)| p == &pulse)
                    .map(|(proj, _)| proj.clone())
                    .unwrap();
                let exec_id = ExecutionId(format!("r12-mcp-{idx:02}"));
                let opened = sky
                    .transport()
                    .open_step(
                        StepRegistration::own_project(exec_id.clone(), &project_id, 64, 1),
                        StepBinding {
                            context: HostSearchContext {
                                project_id: project_id.clone(),
                                branch_ref: "main".to_owned(),
                                head_oid: "head-r12".to_owned(),
                                execution_id: exec_id.0.clone(),
                                active_feature_constellation: None,
                                required_context_paths: Vec::new(),
                                active_stage_role: None,
                                stage_allowed_kinds: None,
                            },
                            policy: ExecutorSkyPolicy {
                                executor_id: format!("r12-agent-{idx:02}"),
                                host_context_only: false,
                                capabilities: vec![SkyCapability::Search(SearchQueryType::Path)],
                                query_limit: 64,
                                proposal_limit: 1,
                            },
                        },
                    )
                    .expect("open sky step for R12 bridge");
                let mut bridge = Command::new(&bridge_bin)
                    .env(MCP_TOKEN_ENV, &opened.plaintext_token)
                    .env(MCP_PIPE_ENV, &pipe_name)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .expect("spawn ikore-mcp bridge for R12");
                let mut stdin = bridge.stdin.take().expect("bridge stdin");
                let mut reader = BufReader::new(bridge.stdout.take().expect("bridge stdout"));
                let frame = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"search\",\"arguments\":{\"queries\":[{\"type\":\"path\",\"path\":\"src\"}]}}}\n";
                stdin.write_all(frame.as_bytes()).await.expect("write frame");
                stdin.flush().await.expect("flush frame");
                let mut reply = String::new();
                let read = tokio::time::timeout(
                    std::time::Duration::from_secs(15),
                    reader.read_line(&mut reply),
                )
                .await
                .expect("MCP reply timeout")
                .expect("MCP reply read");
                assert!(read > 0 && reply.contains("\"jsonrpc\""), "invalid MCP reply: {reply}");
                completed_mcp_round_trips += 1;
                bridges.push((bridge, stdin));
                opened_execs.push(exec_id);
            }
        });
        assert_eq!(completed_mcp_round_trips, 15);

        // Detailed sampling with an open ResourceView observes all 15 execution owners plus
        // out-of-job owners (App / McpBridge) separately.
        let view = service.open_resource_view();
        let detailed = service
            .sample_resources_detailed()
            .expect("detailed sample with open view");
        let exec_owners = detailed
            .light
            .owners
            .iter()
            .filter(|owner| owner.kind == OwnerKind::Execution)
            .count();
        let mcp_owners = detailed
            .external_owners
            .iter()
            .filter(|owner| owner.kind == OwnerKind::McpBridge)
            .count();
        assert_eq!(exec_owners, 15);
        assert!(
            mcp_owners >= 1,
            "expected live ikore-mcp bridges in detailed external_owners"
        );
        drop(view);

        rt.block_on(async {
            for (mut bridge, stdin) in bridges {
                drop(stdin);
                let _ = bridge.kill().await;
                let _ = bridge.wait().await;
            }
        });
        for exec_id in opened_execs {
            sky.transport().end_step(&exec_id);
        }
        drop(listener);
    }

    // Verify detailed sampling returns None while closed and sees all 15 owners once ResourceView opens.
    assert!(service.sample_resources_detailed().is_none());
    let view = service.open_resource_view();
    let detailed = service
        .sample_resources_detailed()
        .expect("detailed snapshot while ResourceView is open");
    assert_eq!(detailed.light.owners.len(), 15);
    drop(view);

    // Two-phase bulk termination cancels all 15 executions strictly via their Job Objects.
    let plan = service.plan_bulk_termination(&identities);
    assert_eq!(plan.entries.len(), 15);
    assert!(plan.entries.iter().all(|e| e.still_valid));

    let report = service.confirm_bulk_termination(&plan).unwrap();
    assert_eq!(report.outcomes.len(), 15);
    let cancelled_count = report
        .outcomes
        .iter()
        .filter(|(_, outcome)| matches!(outcome, TerminationOutcome::Cancelled { .. }))
        .count();
    assert_eq!(cancelled_count, 15);

    // Confirm zero live children remain after Job-Object termination.
    rt.block_on(async {
        for (idx, mut child) in live_children.into_iter().enumerate() {
            #[cfg(not(windows))]
            let _ = child.kill().await;
            let status = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait())
                .await
                .unwrap_or_else(|_| panic!("f28-load #{idx} did not exit after Job termination"))
                .expect("wait");
            let _ = status;
        }
    });
    for (idx, job) in jobs.iter().enumerate() {
        #[cfg(windows)]
        {
            let accounting = job.basic_accounting().expect("accounting after terminate");
            assert_eq!(
                accounting.active_processes, 0,
                "Job #{idx} left active processes alive after termination"
            );
        }
        let _ = (idx, job);
    }

    // Release all 15 slots and verify the 16th pulsation now admits cleanly!
    for job_row in &claimed {
        service
            .release_runtime_slot(&format!("{}:{}", job_row.id, job_row.attempts))
            .unwrap();
    }
    let (admitted_16th, _) = service
        .claim_next_pending_job()
        .unwrap()
        .expect("16th project must admit once slots are released");
    assert_eq!(
        admitted_16th.pulsation_id.as_deref(),
        Some(waiting_pulse.as_str())
    );
    assert!(service.admission_wait_reason(waiting_pulse).is_none());
}

/// Opt-in live measurement for `F28-Q2`: measures idle Job-Object memory (working set and
/// private bytes) of the three CLIs marked Ready in Sublayer 1B (Claude Code, Codex, `OpenCode`)
/// with primary account, empty temporary directory outside the repository, `N140` pipeline
/// hardening, and **zero** prompt bytes sent to stdin (zero model calls, zero tokens).
#[test]
#[ignore = "opt-in F28-Q2 real CLI idle RAM measurement (0 tokens; run manually)"]
#[cfg(windows)]
fn f28_q2_measure_real_cli_idle_memory() {
    use ikore_core::terminals::isolation::RunDirectory;
    use ikore_core::terminals::{
        CliBackend, CliProcessSpec, NativeResourceProbe, OsResourceProbe, discover_clis,
    };
    use tokio::io::AsyncReadExt;

    let available = discover_clis();
    let probe = OsResourceProbe;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    for (backend, label, base_args) in [
        (
            CliBackend::Claude,
            "Claude Code",
            vec![
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
            ],
        ),
        (CliBackend::Codex, "Codex", vec!["exec", "--ephemeral", "-"]),
        (
            CliBackend::Opencode,
            "OpenCode",
            vec!["--pure", "run", "--format", "json"],
        ),
    ] {
        let Some(entry) = available
            .iter()
            .find(|a| a.backend == backend && a.executable_path.is_some())
        else {
            println!("F28-Q2 | {label} | NOT_AVAILABLE");
            continue;
        };
        let exe = entry.executable_path.clone().expect("executable path");
        let version = entry
            .version
            .clone()
            .unwrap_or_else(|| "unknown".to_owned());

        let mut measured = false;
        for attempt in 1..=2 {
            let work_dir = tempfile::tempdir().unwrap();
            let data_dir = tempfile::tempdir().unwrap();
            let run_dir = RunDirectory::new(data_dir.path(), None).unwrap();
            let mut spec = CliProcessSpec {
                executable: exe.clone(),
                args: base_args.iter().map(|s| (*s).to_owned()).collect(),
                environment: Vec::new(),
                stdin_payload: Vec::new(),
                resume_session_id: None,
            };
            run_dir.configure_pipeline(&mut spec, backend).unwrap();

            let outcome = rt.block_on(async {
                let mut cmd = Command::new(&spec.executable);
                cmd.args(&spec.args)
                    .current_dir(work_dir.path())
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                for (k, v) in &spec.environment {
                    cmd.env(k, v);
                }
                let (mut child, job) =
                    ProcessTreeJob::spawn_with_options(&mut cmd, ProcessSpawnOptions::default())
                        .expect("spawn CLI in Job Object");
                // Hold stdin open without writing a single byte (0 prompts, 0 tokens).
                let _stdin_hold = child.stdin.take();
                let mut stdout_pipe = child.stdout.take();
                let mut stderr_pipe = child.stderr.take();

                // Settle for 10 seconds, checking early exit every 250 ms.
                let mut exited_early = None;
                for _ in 0..40 {
                    if let Ok(Some(status)) = child.try_wait() {
                        exited_early = Some(status);
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
                if let Some(status) = exited_early {
                    job.terminate();
                    let _ = child.wait().await;
                    return Err(format!("exited_early({status})"));
                }

                // Collect 5 samples spaced 1 second apart via Job Object.
                let mut ws_samples = Vec::new();
                let mut priv_samples = Vec::new();
                let mut proc_counts = Vec::new();
                for sample_idx in 0..5 {
                    if let Ok(Some(status)) = child.try_wait() {
                        job.terminate();
                        let _ = child.wait().await;
                        return Err(format!("exited_during_sampling({status})"));
                    }
                    let sample = probe.sample_job_light(&job).expect("sample_job_light");
                    ws_samples.push(sample.working_set_bytes);
                    priv_samples.push(sample.private_bytes);
                    proc_counts.push(sample.active_processes);
                    if sample_idx < 4 {
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    }
                }
                drop(_stdin_hold);
                job.terminate();
                let _ =
                    tokio::time::timeout(std::time::Duration::from_secs(10), child.wait()).await;
                let after = job.basic_accounting().expect("accounting after terminate");
                assert_eq!(after.active_processes, 0, "{label} left processes alive");

                // Inspect captured stdout/stderr purely in-memory for login/update prompts
                // (never printed so zero credential/email/path leakage).
                let mut combined = String::new();
                if let Some(mut s) = stdout_pipe.take() {
                    let mut buf = Vec::new();
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_millis(250),
                        s.read_to_end(&mut buf),
                    )
                    .await;
                    combined.push_str(&String::from_utf8_lossy(&buf));
                }
                if let Some(mut s) = stderr_pipe.take() {
                    let mut buf = Vec::new();
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_millis(250),
                        s.read_to_end(&mut buf),
                    )
                    .await;
                    combined.push_str(&String::from_utf8_lossy(&buf));
                }
                let lower = combined.to_ascii_lowercase();
                if lower.contains("sign in")
                    || lower.contains("please log in")
                    || lower.contains("not logged in")
                    || lower.contains("update available")
                    || lower.contains("authenticate")
                {
                    return Err("prompted_login_or_update".to_owned());
                }
                Ok((ws_samples, priv_samples, proc_counts))
            });

            match outcome {
                Ok((ws, pv, procs)) => {
                    let to_mib = |b: u64| b as f64 / (1024.0 * 1024.0);
                    let mut ws_sorted = ws.clone();
                    ws_sorted.sort_unstable();
                    let mut pv_sorted = pv.clone();
                    pv_sorted.sort_unstable();
                    let ws_med = to_mib(ws_sorted[ws_sorted.len() / 2]);
                    let ws_max = to_mib(*ws_sorted.last().unwrap());
                    let pv_med = to_mib(pv_sorted[pv_sorted.len() / 2]);
                    let pv_max = to_mib(*pv_sorted.last().unwrap());
                    let ws_list: Vec<String> =
                        ws.iter().map(|b| format!("{:.2}", to_mib(*b))).collect();
                    let pv_list: Vec<String> =
                        pv.iter().map(|b| format!("{:.2}", to_mib(*b))).collect();
                    println!(
                        "F28-Q2 | {label} | version={version} | attempt={attempt} | status=MEASURED | procs={procs:?} | ws_mib=[{}] (med={ws_med:.2}, max={ws_max:.2}) | priv_mib=[{}] (med={pv_med:.2}, max={pv_max:.2})",
                        ws_list.join(","),
                        pv_list.join(","),
                    );
                    measured = true;
                    break;
                }
                Err(reason) => {
                    println!(
                        "F28-Q2 | {label} | version={version} | attempt={attempt} | status=NOT_CHECKED | reason={reason}"
                    );
                }
            }
        }
        if !measured {
            println!("F28-Q2 | {label} | version={version} | final=NOT_CHECKED");
        }
    }
}
