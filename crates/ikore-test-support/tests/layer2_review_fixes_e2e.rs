//! Feature 28 Layer 2 post-review regression tests (`G1`–`G11`) exercising REAL product paths
//! (supervisor loop, `claim_next_pending_job`, stage failure handler, `TerminalService` + `cli_fixture`,
//! `sky_mcp_injection`, `custom_pipelines`).
//!
//! Zero network, zero keyring, zero real providers, zero sleep synchronization for clocks.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ikore_contracts::AgentRole;
use ikore_contracts::pipeline_file::{AgentFallbackConfigV1, AgentFallbackReserveV1};
use ikore_core::host::admission::{AdmissionWarning, WaitReason};
use ikore_core::host::quota_runtime::{
    CliFailureAlert, DEFAULT_PIPELINE_ID, InMemoryQuotaUsageProvider, QuotaUsageProvider,
    QuotaWaitStatus, RetrySmallerContextOutcome,
};
use ikore_core::llm::{Clock, LlmEventEnvelope, LlmEventSink};
use ikore_core::orchestration::{
    CodeContextFacts, CodeSnippet, CollectionBudget, ContentSha256, ContextCoverage,
    ContextPackageV1, CoverageState, DocumentationAvailability, ExtractorRevision,
    RelativeSourcePath, SchemaV1, SourceRevision,
};
use ikore_core::persistence_service::{
    CancelPulsationJobsRequest, CreateProjectRequest, CreatePulsationRequest,
    GetPulsationRuntimeSnapshotRequest, PersistenceService,
};
use ikore_core::terminals::{
    AgentExecutionMode, CliBackend, CliModelSelectionSource, JobDetailedSample, JobLightSample,
    NativeResourceProbe, OsProcessIdentity, ProcessTreeJob, RawProcessEntry, SystemMemory,
    TerminalEventEnvelope, TerminalEventSink, TerminalService, ThinkingLevel,
    UpdateCliAgentConfigRequest,
};
use ikore_test_support::{
    FixedEmbeddingGateway, FixedJitter, IsolatedTestEnvironment, ManualClock, MemoryCredentialStore,
};
use rusqlite::params;
use tokio_util::sync::CancellationToken;

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

#[derive(Default)]
struct NullLlmSink;
impl LlmEventSink for NullLlmSink {
    fn emit(&self, _envelope: &LlmEventEnvelope) {}
}

struct FakeProbe {
    total_bytes: u64,
    available_bytes: Mutex<u64>,
    job_sample: Mutex<JobLightSample>,
}

impl FakeProbe {
    fn new(total_gib: u64, available_gib: u64) -> Self {
        Self {
            total_bytes: total_gib * GIB,
            available_bytes: Mutex::new(available_gib * GIB),
            job_sample: Mutex::new(JobLightSample::default()),
        }
    }

    fn set_available_bytes(&self, bytes: u64) {
        *self
            .available_bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = bytes;
    }

    fn set_job_sample(&self, sample: JobLightSample) {
        *self
            .job_sample
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = sample;
    }
}

impl NativeResourceProbe for FakeProbe {
    fn logical_cores(&self) -> u32 {
        8
    }

    fn system_memory(&self) -> std::io::Result<SystemMemory> {
        Ok(SystemMemory {
            total_bytes: self.total_bytes,
            available_bytes: *self
                .available_bytes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        })
    }

    fn sample_job_light(&self, _job: &ProcessTreeJob) -> std::io::Result<JobLightSample> {
        Ok(*self
            .job_sample
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    fn sample_job_detailed(&self, _job: &ProcessTreeJob) -> std::io::Result<JobDetailedSample> {
        Ok(JobDetailedSample::default())
    }

    fn sample_process_table(&self) -> std::io::Result<Vec<RawProcessEntry>> {
        Ok(Vec::new())
    }

    fn read_process_identity(&self, _pid: u32) -> std::io::Result<Option<OsProcessIdentity>> {
        Ok(None)
    }
}

struct TestEnv {
    env: IsolatedTestEnvironment,
    service: PersistenceService,
    clock: Arc<ManualClock>,
    project_id: String,
}

impl TestEnv {
    fn new(name: &str) -> Self {
        let env = IsolatedTestEnvironment::new();
        let clock = Arc::new(ManualClock::new(
            "2026-12-16T10:00:00Z".parse().expect("fixed time"),
        ));
        let service = PersistenceService::initialize_with_dependencies(
            env.data_dir(),
            Arc::new(NullLlmSink),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(FixedEmbeddingGateway::default()),
            clock.clone(),
            Arc::new(FixedJitter::default()),
            reqwest::Client::new(),
        )
        .expect("init isolated persistence service");
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: env.workspace_dir().to_string_lossy().into_owned(),
                name: Some(name.to_owned()),
            })
            .expect("create project")
            .project;
        Self {
            env,
            service,
            clock,
            project_id: project.id,
        }
    }
}

#[derive(Default)]
struct CollectSink(Mutex<Vec<TerminalEventEnvelope>>);

impl TerminalEventSink for CollectSink {
    fn emit(&self, envelope: &TerminalEventEnvelope) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(envelope.clone());
    }
}

fn cli_fixture_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cli_fixture"))
}

/// Installs fast `cli_fixture` stubs for all 5 official CLIs in `bin_dir` and sets `PATH`
/// so `refresh_discovery()` never probes real machine CLIs.
fn install_all_fake_clis(bin_dir: &std::path::Path, claude_stream: &str) {
    fs::create_dir_all(bin_dir).expect("create fake-bin");
    let src = cli_fixture_binary();
    for name in ["codex", "claude", "gemini", "opencode", "agy"] {
        let dst = bin_dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        fs::copy(&src, &dst).expect("copy cli_fixture");
    }
    fs::write(bin_dir.join("claude.fixture-state"), "stream_replay").expect("write fixture state");
    fs::write(bin_dir.join("claude.fixture-stream.jsonl"), claude_stream)
        .expect("write fixture stream");
    // SAFETY: cargo-nextest runs every integration test in an isolated OS process.
    unsafe {
        std::env::set_var("PATH", std::env::join_paths([bin_dir]).expect("join PATH"));
    }
}

fn configure_role_cli(
    terminals: &TerminalService,
    project_id: &str,
    role: AgentRole,
    mode: AgentExecutionMode,
    backend: CliBackend,
    model: Option<&str>,
) {
    terminals
        .repository()
        .ensure_project_configs(project_id, false)
        .expect("ensure project configs");
    let current = terminals
        .repository()
        .get_config(project_id, role)
        .expect("get role config");
    terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: project_id.to_owned(),
            agent_role: role,
            execution_mode: mode,
            backend,
            model: model.map(str::to_owned),
            model_profile: None,
            model_source: CliModelSelectionSource::Manual,
            thinking_level: ThinkingLevel::Default,
            custom_executable: None,
            custom_args: Vec::new(),
            custom_risk_ack: false,
            cli_silence_timeout_ms: None,
            expected_version: current.version,
        })
        .expect("update role config");
}

fn run_supervisor_until(
    rt: &tokio::runtime::Runtime,
    service: &PersistenceService,
    predicate: impl Fn() -> bool,
) {
    rt.block_on(async {
        let cancel = CancellationToken::new();
        let sup_service = service.clone();
        let sup_cancel = cancel.clone();
        let sup_handle = tokio::spawn(async move {
            sup_service.run_job_worker_until(sup_cancel).await;
        });

        for _ in 0..400 {
            if predicate() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        cancel.cancel();
        let _ = sup_handle.await;
    });
}

fn sample_shrinkable_context_package(project_id: &str, pulsation_id: &str) -> ContextPackageV1 {
    let body = (1..=20)
        .map(|i| format!("pub fn step_{i}() {{ /* detailed auth implementation line {i} */ }}"))
        .collect::<Vec<_>>()
        .join("\n");
    let source_a = SourceRevision {
        project_id: project_id.to_owned(),
        relative_path: RelativeSourcePath::new("src/auth/login.rs").expect("valid path"),
        content_sha256: ContentSha256::of(body.as_bytes()),
    };
    let source_b = SourceRevision {
        project_id: project_id.to_owned(),
        relative_path: RelativeSourcePath::new("src/auth/tokens.rs").expect("valid path"),
        content_sha256: ContentSha256::of(b"pub fn issue_token() {}\n"),
    };
    ContextPackageV1 {
        schema_version: SchemaV1,
        pulsation_id: pulsation_id.to_owned(),
        input_revision: 1,
        ruleset_version: "1".to_owned(),
        observed_base_epoch: 1,
        budget: CollectionBudget::default(),
        facts: CodeContextFacts {
            schema_version: SchemaV1,
            project_id: project_id.to_owned(),
            extractor: ExtractorRevision {
                name: "tree-sitter".to_owned(),
                version: "2".to_owned(),
                policy_version: "2".to_owned(),
                resolution_context: None,
            },
            scope: "src/auth".to_owned(),
            candidate_set_sha256: None,
            sources: vec![source_a.clone(), source_b.clone()],
            snippets: vec![
                CodeSnippet {
                    source: source_a,
                    start_line: 1,
                    end_line: 20,
                    content: body.clone(),
                },
                CodeSnippet {
                    source: source_b,
                    start_line: 1,
                    end_line: 1,
                    content: "pub fn issue_token() {}\n".to_owned(),
                },
            ],
            symbols: Vec::new(),
            references: Vec::new(),
            coverage: ContextCoverage {
                state: CoverageState::Complete,
                documentation: DocumentationAvailability::Unknown,
                enumerated_files: 2,
                read_bytes: body.len() as u64 + 24,
                truncated: false,
                diagnostics: vec!["verbose diagnostic entry".to_owned()],
            },
        },
        created_at: "2026-12-16T10:00:00Z".to_owned(),
    }
}

// =============================================================================
// GROUP 1 — G1, G2, G3 (Quota Admission, Quota Wait/Resume, Structured Alerts)
// =============================================================================

#[test]
fn g1_real_claim_next_pending_job_enforces_quota_limit_for_background_stage() {
    let t = TestEnv::new("G1 Quota Admission");
    let service = t.service.clone();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let terminals = TerminalService::new(
        service.database_path(),
        rt.handle().clone(),
        Arc::new(CollectSink::default()),
    )
    .expect("init terminals");
    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::IntakeRouter,
        AgentExecutionMode::CliProcess,
        CliBackend::Claude,
        Some("claude-sonnet-4-6"),
    );

    let pulse = service
        .create_pulsation(CreatePulsationRequest {
            project_id: t.project_id.clone(),
            feature_name: "G1 Background Feature".into(),
        })
        .expect("create pulsation")
        .pulsation;
    {
        let db = rusqlite::Connection::open(service.database_path()).unwrap();
        db.execute(
            "UPDATE jobs SET origin='background' WHERE pulsation_id=?1 AND status='pending'",
            [&pulse.id],
        )
        .unwrap();
    }

    let meter = Arc::new(InMemoryQuotaUsageProvider::new());
    meter.set_known(
        CliBackend::Claude,
        "primary",
        92.0,
        Some("5h".to_owned()),
        None,
    );
    service.set_quota_usage_provider(Some(meter as Arc<dyn QuotaUsageProvider>));

    // 1. Background stage job at 92% quota stays pending with WaitReason::QuotaLimit.
    let claimed = service
        .claim_next_pending_job()
        .expect("claim_next_pending_job");
    assert!(
        claimed.is_none(),
        "G1: background stage job on Claude at 92% quota MUST NOT be claimed (claimed: {:?})",
        claimed.map(|(j, _)| j.id)
    );
    assert!(
        matches!(
            service.admission_wait_reason(&pulse.id),
            Some(WaitReason::QuotaLimit {
                used_percent: 92,
                ..
            })
        ),
        "G1: expected WaitReason::QuotaLimit(92%), got {:?}",
        service.admission_wait_reason(&pulse.id)
    );

    // 2. Switching the same job to developer origin admits it with QuotaLimitApproaching warning!
    {
        let db = rusqlite::Connection::open(service.database_path()).unwrap();
        db.execute(
            "UPDATE jobs SET origin='developer' WHERE pulsation_id=?1 AND status='pending'",
            [&pulse.id],
        )
        .unwrap();
    }
    let (dev_job, _) = service
        .claim_next_pending_job()
        .expect("claim dev job")
        .expect("G1: developer-origin stage job at 92% must be admitted with warning");
    assert_eq!(dev_job.pulsation_id.as_deref(), Some(pulse.id.as_str()));
    let status = service.admission_status().expect("admission status");
    assert!(
        status.warnings.iter().any(|w| matches!(
            w,
            AdmissionWarning::QuotaLimitApproaching {
                used_percent: 92,
                limit_percent: 90,
                ..
            }
        )),
        "G1: developer admission at 92% must emit QuotaLimitApproaching warning (got {:?})",
        status.warnings
    );

    // Clean up slot & create a second background job to verify `mayExceedQuota` override.
    {
        let db = rusqlite::Connection::open(service.database_path()).unwrap();
        db.execute("DELETE FROM runtime_slots", []).unwrap();
        db.execute(
            "UPDATE jobs SET status='pending', origin='background' WHERE id=?1",
            [&dev_job.id],
        )
        .unwrap();
    }
    service
        .set_pipeline_may_exceed_quota(&t.project_id, DEFAULT_PIPELINE_ID, true)
        .expect("enable mayExceedQuota");
    let (override_job, _) = service
        .claim_next_pending_job()
        .expect("claim with mayExceedQuota")
        .expect("G1: background job with mayExceedQuota enabled must be admitted");
    assert_eq!(override_job.id, dev_job.id);

    // 3. API-direct stage returns NotApplicable (never blocked by Claude 92% quota).
    service
        .set_pipeline_may_exceed_quota(&t.project_id, DEFAULT_PIPELINE_ID, false)
        .expect("disable mayExceedQuota");
    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::IntakeRouter,
        AgentExecutionMode::ApiDirect,
        CliBackend::Claude,
        Some("claude-sonnet-4-6"),
    );
    {
        let db = rusqlite::Connection::open(service.database_path()).unwrap();
        db.execute("DELETE FROM runtime_slots", []).unwrap();
        db.execute(
            "UPDATE jobs SET status='pending', origin='background' WHERE id=?1",
            [&dev_job.id],
        )
        .unwrap();
    }
    let (api_job, _) = service
        .claim_next_pending_job()
        .expect("claim api-direct stage")
        .expect("G1: API-direct stage must not be blocked by CLI quota (NotApplicable)");
    assert_eq!(api_job.id, dev_job.id);
}

#[test]
fn g1_real_claim_next_pending_job_uses_measured_per_cli_ram_weights() {
    let t = TestEnv::new("G1 Per-CLI RAM Weights");
    let service = t.service.clone();

    // 16 GiB total (10% reserve = 1,638 MiB), 2 GiB free (2,048 MiB) -> 409 MiB headroom!
    // Codex measured weight = 96 MiB (fits!); OpenCode measured weight = 1,280 MiB (blocked!).
    service
        .host()
        .resources()
        .set_probe(Arc::new(FakeProbe::new(16, 2)) as Arc<dyn NativeResourceProbe>);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let terminals = TerminalService::new(
        service.database_path(),
        rt.handle().clone(),
        Arc::new(CollectSink::default()),
    )
    .expect("init terminals");
    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::IntakeRouter,
        AgentExecutionMode::CliProcess,
        CliBackend::Opencode,
        Some("openai/gpt-5.4"),
    );

    let pulse = service
        .create_pulsation(CreatePulsationRequest {
            project_id: t.project_id.clone(),
            feature_name: "G1 OpenCode Weight Test".into(),
        })
        .expect("create pulsation")
        .pulsation;

    // OpenCode (1,280 MiB) exceeds the 409 MiB headroom -> MUST wait with InsufficientFreeRam(1280 MiB)!
    let claimed = service.claim_next_pending_job().expect("claim opencode");
    assert!(
        claimed.is_none(),
        "G1: OpenCode (1280 MiB) must wait when only 409 MiB headroom exists above reserve"
    );
    assert!(
        matches!(
            service.admission_wait_reason(&pulse.id),
            Some(WaitReason::InsufficientFreeRam { required_bytes, .. }) if required_bytes == 1280 * MIB
        ),
        "G1: expected InsufficientFreeRam with OpenCode 1280 MiB weight, got {:?}",
        service.admission_wait_reason(&pulse.id)
    );

    // Switching the project role to Codex (96 MiB) fits inside the same 409 MiB headroom -> admitted!
    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::IntakeRouter,
        AgentExecutionMode::CliProcess,
        CliBackend::Codex,
        Some("gpt-5.4"),
    );
    let claimed_codex = service
        .claim_next_pending_job()
        .expect("claim codex")
        .expect("G1: Codex (96 MiB) must be admitted within 409 MiB headroom");
    assert_eq!(
        claimed_codex.0.pulsation_id.as_deref(),
        Some(pulse.id.as_str())
    );
}

#[test]
fn g2_real_supervisor_parks_quota_exhausted_stage_preserves_ownership_without_cli_fallback_checkpoint()
 {
    let t = TestEnv::new("G2 Quota Wait");
    let service = t.service.clone();

    let reset_unix = t.clock.now().timestamp() + 3600;
    let stream = format!(
        "# exit: 1\n\
         {{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-quota-sess-1\",\"model\":\"claude-sonnet-4-6\"}}\n\
         {{\"type\":\"rate_limit_event\",\"rate_limit_info\":{{\"status\":\"rejected\",\"rateLimitType\":\"five_hour\",\"resetsAt\":{reset_unix}}},\"session_id\":\"claude-quota-sess-1\"}}\n\
         {{\"type\":\"result\",\"subtype\":\"error\",\"is_error\":true,\"result\":\"Quota exhausted\",\"session_id\":\"claude-quota-sess-1\"}}\n"
    );
    install_all_fake_clis(&t.env.data_dir().join("g2-fake-bin"), &stream);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let terminals = rt.block_on(async {
        let term = Arc::new(
            TerminalService::new(
                service.database_path(),
                tokio::runtime::Handle::current(),
                Arc::new(CollectSink::default()),
            )
            .expect("init terminals"),
        );
        let _ = term.refresh_discovery().await;
        term
    });
    service.attach_terminal_service(terminals.clone());
    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::IntakeRouter,
        AgentExecutionMode::CliProcess,
        CliBackend::Claude,
        Some("claude-sonnet-4-6"),
    );

    let pulse = service
        .create_pulsation(CreatePulsationRequest {
            project_id: t.project_id.clone(),
            feature_name: "G2 Quota Wait Feature".into(),
        })
        .expect("create pulsation")
        .pulsation;

    {
        let db = rusqlite::Connection::open(service.database_path()).unwrap();
        db.execute(
            "INSERT INTO write_owners(project, path_key, path, execution) VALUES (?1, ?2, ?3, ?4)",
            params![&t.project_id, "src/lib.rs", "src/lib.rs", &pulse.id],
        )
        .unwrap();
    }

    run_supervisor_until(&rt, &service, || {
        let db = rusqlite::Connection::open(service.database_path()).unwrap();
        let waiting_quota: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM quota_wait_states WHERE execution_id=?1 AND status='waiting'",
                [&pulse.id],
                |r| r.get(0),
            )
            .unwrap();
        let checkpoint_or_failed: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM pulsations WHERE id=?1 AND status IN ('checkpoint','failed')",
                [&pulse.id],
                |r| r.get(0),
            )
            .unwrap();
        waiting_quota > 0 || checkpoint_or_failed > 0
    });

    // 1. Parked in quota_wait_states with structured reset time & session_id.
    let waits = service
        .list_quota_wait_states(Some(&t.project_id))
        .expect("list quota waits");
    assert_eq!(waits.len(), 1, "G2: expected 1 quota wait, got {:?}", waits);
    assert_eq!(waits[0].execution_id, pulse.id);
    assert_eq!(waits[0].status, QuotaWaitStatus::Waiting);
    assert_eq!(waits[0].display_status, "Continues at 11:00");
    assert_eq!(waits[0].session_id.as_deref(), Some("claude-quota-sess-1"));
    assert_eq!(waits[0].quota_window.as_deref(), Some("five_hour"));

    // 2. Surfaced in the real UI read model (`PulsationRuntimeSnapshot.quota_waits`).
    let snapshot = service
        .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
            project_id: t.project_id.clone(),
        })
        .expect("runtime snapshot")
        .snapshot;
    assert_eq!(snapshot.quota_waits.len(), 1);
    assert_eq!(
        snapshot.quota_waits[0].record.display_status,
        "Continues at 11:00"
    );
    assert!(snapshot.quota_waits[0].alert.is_some());

    // 3. Zero blocking cli_fallback checkpoint, runtime slot released, file ownership kept (N35, N55).
    let db = rusqlite::Connection::open(service.database_path()).unwrap();
    let fallback_checkpoints: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM checkpoints WHERE pulsation_id=?1 AND kind='cli_fallback' AND status='waiting'",
            [&pulse.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fallback_checkpoints, 0);
    let slots: i64 = db
        .query_row("SELECT COUNT(*) FROM runtime_slots", [], |r| r.get(0))
        .unwrap();
    assert_eq!(slots, 0, "G2: runtime slot must be released while parked");
    let held_owners: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM write_owners WHERE project=?1 AND execution=?2",
            params![&t.project_id, &pulse.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(held_owners, 1, "G2: N35 file ownership must stay held");

    // 4. Cancelling cleans up quota_wait_states (Lesson 8).
    service
        .cancel_pulsation_jobs(CancelPulsationJobsRequest {
            pulsation_id: pulse.id.clone(),
        })
        .expect("cancel pulsation");
    let snapshot_after = service
        .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
            project_id: t.project_id.clone(),
        })
        .expect("runtime snapshot after cancel")
        .snapshot;
    assert!(
        snapshot_after.quota_waits.is_empty(),
        "G2 Lesson 8: cancelling must clear active quota wait state"
    );
}

#[test]
fn g2_six_waiting_executions_resume_in_three_batches_via_real_supervisor_in_priority_order_and_survive_restart()
 {
    let t = TestEnv::new("G2 Batched Supervisor Resume");
    let service = t.service.clone();

    // Create 6 real pulsations across 6 separate projects so none serializes behind another,
    // all parked on the exact same reset time T with mixed priorities:
    // p0=Background, p1=Developer, p2=Viewing, p3=Background, p4=Developer, p5=Background.
    let reset_at = t.clock.now() + chrono::Duration::minutes(30);
    let priorities = [
        ikore_core::host::admission::AdmissionPriority::Background,
        ikore_core::host::admission::AdmissionPriority::Developer,
        ikore_core::host::admission::AdmissionPriority::Viewing,
        ikore_core::host::admission::AdmissionPriority::Background,
        ikore_core::host::admission::AdmissionPriority::Developer,
        ikore_core::host::admission::AdmissionPriority::Background,
    ];
    let mut pulse_ids = Vec::new();
    for (idx, priority) in priorities.iter().enumerate() {
        let ws = t.env.workspace_dir().join(format!("proj-{idx}"));
        fs::create_dir_all(&ws).unwrap();
        let proj = service
            .create_project(CreateProjectRequest {
                workspace_path: ws.to_string_lossy().into_owned(),
                name: Some(format!("Project {idx}")),
            })
            .unwrap()
            .project;
        let pulse = service
            .create_pulsation(CreatePulsationRequest {
                project_id: proj.id.clone(),
                feature_name: format!("Feature {idx}"),
            })
            .unwrap()
            .pulsation;
        // Park its pending job into quota-wait state (far future available_at) + keep write ownership.
        {
            let db = rusqlite::Connection::open(service.database_path()).unwrap();
            db.execute(
                "UPDATE jobs SET available_at='9999-12-31T23:59:59Z' WHERE pulsation_id=?1",
                [&pulse.id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO write_owners(project, path_key, path, execution) VALUES (?1, ?2, ?3, ?4)",
                params![&proj.id, "src/main.rs", "src/main.rs", &pulse.id],
            )
            .unwrap();
        }
        service
            .park_execution_for_quota(
                &pulse.id,
                &proj.id,
                CliBackend::Claude,
                "primary",
                Some(&format!("sess-{idx}")),
                *priority,
                Some(reset_at),
                Some("5h"),
                true,
            )
            .unwrap();
        t.clock.advance(chrono::Duration::seconds(1));
        pulse_ids.push(pulse.id);
    }

    // Install quota meter with healthy headroom after reset.
    let meter = Arc::new(InMemoryQuotaUsageProvider::new());
    meter.set_known(
        CliBackend::Claude,
        "primary",
        10.0,
        Some("5h".to_owned()),
        None,
    );
    service.set_quota_usage_provider(Some(meter.clone() as Arc<dyn QuotaUsageProvider>));

    // Before reset time T: supervisor step resumes 0!
    let before = service.step_quota_resume_batches().unwrap();
    assert!(before.dispatched.is_empty());
    assert_eq!(before.remaining_waiting, 6);

    // Advance clock to reset time T.
    t.clock.advance(chrono::Duration::seconds(30 * 60));

    // Hold global CLI cap via a ManualExecutionGuard so we observe pure supervisor quota-resume
    // batching cleanly without claiming jobs onto an unconfigured LLM.
    let _hold_cap = {
        let mut l = service.host().limits();
        l.max_concurrent_clis = 1;
        service.update_host_limits(l).unwrap();
        service
            .admit_manual_execution(&t.project_id, "hold-slot", None)
            .unwrap()
    };

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let count_resumed = |svc: &PersistenceService| -> Vec<String> {
        svc.list_quota_wait_states(None)
            .unwrap()
            .into_iter()
            .filter(|r| r.status == QuotaWaitStatus::Resumed)
            .map(|r| r.execution_id)
            .collect()
    };

    // Batch 1 (at T): supervisor MUST resume EXACTLY 2: p2 (Viewing) and p1 (Developer #1)!
    run_supervisor_until(&rt, &service, || count_resumed(&service).len() >= 2);
    let batch1 = count_resumed(&service);
    assert_eq!(batch1.len(), 2, "Batch 1 must dispatch exactly 2");
    assert!(
        batch1.contains(&pulse_ids[2]),
        "Viewing (p2) must resume first"
    );
    assert!(
        batch1.contains(&pulse_ids[1]),
        "Developer #1 (p1) must resume second"
    );

    // Advance 5 s (< 10 s batch interval): still only 2 resumed!
    t.clock.advance(chrono::Duration::seconds(5));
    let mid = service.step_quota_resume_batches().unwrap();
    assert!(mid.dispatched.is_empty(), "Must wait 10 s between batches");

    // Batch 2 (at T + 10 s): supervisor resumes EXACTLY 2 more: p4 (Developer #2) and p0 (Background #1)!
    t.clock.advance(chrono::Duration::seconds(5));
    run_supervisor_until(&rt, &service, || count_resumed(&service).len() >= 4);
    let batch2 = count_resumed(&service);
    assert_eq!(batch2.len(), 4, "Batch 2 must bring total resumed to 4");
    assert!(
        batch2.contains(&pulse_ids[4]),
        "Developer #2 (p4) must resume in batch 2"
    );
    assert!(
        batch2.contains(&pulse_ids[0]),
        "Background #1 (p0) must resume in batch 2"
    );

    // Simulate APP RESTART (Lesson 8): instantiate a brand-new PersistenceService on the same data_dir!
    let restarted_clock = Arc::new(ManualClock::new(
        t.clock.now() + chrono::Duration::seconds(10),
    ));
    let restarted = PersistenceService::initialize_with_dependencies(
        t.env.data_dir(),
        Arc::new(NullLlmSink),
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(FixedEmbeddingGateway::default()),
        restarted_clock,
        Arc::new(FixedJitter::default()),
        reqwest::Client::new(),
    )
    .expect("restarted PersistenceService");
    restarted.set_quota_usage_provider(Some(meter as Arc<dyn QuotaUsageProvider>));
    let _hold_cap2 = {
        let mut l = restarted.host().limits();
        l.max_concurrent_clis = 1;
        restarted.update_host_limits(l).unwrap();
        restarted
            .admit_manual_execution(&t.project_id, "hold-slot-2", None)
            .unwrap()
    };

    // Batch 3 after restart (at T + 20 s): resumes final 2: p3 (Background #2) and p5 (Background #3)!
    run_supervisor_until(&rt, &restarted, || count_resumed(&restarted).len() >= 6);
    let batch3 = count_resumed(&restarted);
    assert_eq!(
        batch3.len(),
        6,
        "All 6 must be resumed across 3 batches including after restart"
    );
    assert!(batch3.contains(&pulse_ids[3]));
    assert!(batch3.contains(&pulse_ids[5]));

    // Every resumed job now has `available_at IS NULL` (claimable!) and file ownership intact!
    let db = rusqlite::Connection::open(service.database_path()).unwrap();
    let claimable: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM jobs WHERE status='pending' AND available_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(claimable, 6);
    let owners: i64 = db
        .query_row("SELECT COUNT(*) FROM write_owners", [], |r| r.get(0))
        .unwrap();
    assert_eq!(owners, 6, "All 6 executions must keep file ownership");
}

#[test]
fn g2_unknown_reset_shows_reset_time_unknown_and_escalates_after_5_failed_resumes() {
    let t = TestEnv::new("G2 Unknown Reset");
    let service = t.service.clone();

    let stream = "\
        # exit: 1\n\
        {\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-unknown-reset\",\"model\":\"claude-sonnet-4-6\"}\n\
        {\"type\":\"rate_limit_event\",\"rate_limit_info\":{\"status\":\"rejected\",\"rateLimitType\":\"five_hour\"},\"session_id\":\"claude-unknown-reset\"}\n\
        {\"type\":\"result\",\"subtype\":\"error\",\"is_error\":true,\"result\":\"Quota exhausted\",\"session_id\":\"claude-unknown-reset\"}\n";
    install_all_fake_clis(&t.env.data_dir().join("g2-unknown-bin"), stream);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let terminals = rt.block_on(async {
        let term = Arc::new(
            TerminalService::new(
                service.database_path(),
                tokio::runtime::Handle::current(),
                Arc::new(CollectSink::default()),
            )
            .expect("init terminals"),
        );
        let _ = term.refresh_discovery().await;
        term
    });
    service.attach_terminal_service(terminals.clone());
    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::IntakeRouter,
        AgentExecutionMode::CliProcess,
        CliBackend::Claude,
        Some("claude-sonnet-4-6"),
    );

    let pulse = service
        .create_pulsation(CreatePulsationRequest {
            project_id: t.project_id.clone(),
            feature_name: "G2 Unknown Reset Feature".into(),
        })
        .unwrap()
        .pulsation;

    run_supervisor_until(&rt, &service, || {
        !service
            .list_quota_wait_states(Some(&t.project_id))
            .unwrap()
            .is_empty()
    });

    let waits = service.list_quota_wait_states(Some(&t.project_id)).unwrap();
    assert_eq!(waits.len(), 1);
    assert_eq!(waits[0].display_status, "Reset time unknown");
    assert!(waits[0].waiting_quota_until.is_none());
    assert!(
        waits[0].next_attempt_at.is_some(),
        "Unknown reset must still schedule backoff probe"
    );

    // Keep meter at 100% -> backoff 1, 2, 4, 8 min -> escalates to NeedsHuman on 5th failed attempt!
    let meter = Arc::new(InMemoryQuotaUsageProvider::new());
    meter.set_known(
        CliBackend::Claude,
        "primary",
        100.0,
        Some("5h".to_owned()),
        None,
    );
    service.set_quota_usage_provider(Some(meter as Arc<dyn QuotaUsageProvider>));

    for step_minutes in [1u64, 1, 2, 4, 8] {
        t.clock
            .advance(chrono::Duration::seconds((step_minutes * 60 + 1) as i64));
        let _ = service.step_quota_resume_batches().unwrap();
    }
    let waits = service.list_quota_wait_states(Some(&t.project_id)).unwrap();
    assert_eq!(waits[0].status, QuotaWaitStatus::NeedsHuman);
    assert!(
        waits[0]
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("5 attempts") && e.contains("Developer action required")),
        "Escalation must include visible reason: {:?}",
        waits[0].last_error
    );
    let _ = pulse;
}

#[test]
fn g3_real_cli_401_third_attempt_names_account_and_403_is_distinct_permission_denied() {
    let t = TestEnv::new("G3 Auth 401 vs 403");
    let service = t.service.clone();

    // Register a named extra account "Work" and bind the project to it so we verify the account
    // name appears verbatim in the 401x3 expired-login alert!
    let account = service
        .register_extra_cli_account(CliBackend::Claude, "Work")
        .expect("register Work account");
    service
        .set_project_cli_account(&t.project_id, CliBackend::Claude, Some(&account.id))
        .expect("bind Work account");

    let bin_dir = t.env.data_dir().join("g3-auth-bin");
    let stream_401 = "\
        # exit: 1\n\
        {\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"auth-401-sess\",\"model\":\"claude-sonnet-4-6\"}\n\
        {\"type\":\"system\",\"subtype\":\"api_retry\",\"attempt\":1,\"error_status\":401,\"error\":\"authentication_failed\"}\n\
        {\"type\":\"system\",\"subtype\":\"api_retry\",\"attempt\":2,\"error_status\":401,\"error\":\"authentication_failed\"}\n\
        {\"type\":\"system\",\"subtype\":\"api_retry\",\"attempt\":3,\"error_status\":401,\"error\":\"authentication_failed\"}\n\
        {\"type\":\"result\",\"subtype\":\"error\",\"is_error\":true,\"api_error_status\":401,\"result\":\"401 Unauthorized\"}\n";
    install_all_fake_clis(&bin_dir, stream_401);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let terminals = rt.block_on(async {
        let term = Arc::new(
            TerminalService::new(
                service.database_path(),
                tokio::runtime::Handle::current(),
                Arc::new(CollectSink::default()),
            )
            .expect("init terminals"),
        );
        let _ = term.refresh_discovery().await;
        term
    });
    service.attach_terminal_service(terminals.clone());
    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::IntakeRouter,
        AgentExecutionMode::CliProcess,
        CliBackend::Claude,
        Some("claude-sonnet-4-6"),
    );

    let p401 = service
        .create_pulsation(CreatePulsationRequest {
            project_id: t.project_id.clone(),
            feature_name: "G3 401 Feature".into(),
        })
        .unwrap()
        .pulsation;

    run_supervisor_until(&rt, &service, || {
        !service
            .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
                project_id: t.project_id.clone(),
            })
            .unwrap()
            .snapshot
            .cli_alerts
            .is_empty()
    });

    let snap401 = service
        .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
            project_id: t.project_id.clone(),
        })
        .unwrap()
        .snapshot;
    let auth_expired = snap401.cli_alerts.iter().find(|a| {
        matches!(
            a,
            CliFailureAlert::AuthExpired {
                execution_id,
                account_label,
                attempts,
                message,
                ..
            } if execution_id == &p401.id
                && account_label == "Work"
                && *attempts >= 3
                && message.contains("Login expired")
                && message.contains("Work")
        )
    });
    assert!(
        auth_expired.is_some(),
        "G3: 401 on 3rd attempt must emit AuthExpired naming account 'Work' (got {:?})",
        snap401.cli_alerts
    );

    // Clean up p401 and run HTTP 403 permission-denied through the exact same path!
    service
        .cancel_pulsation_jobs(CancelPulsationJobsRequest {
            pulsation_id: p401.id.clone(),
        })
        .unwrap();

    let stream_403 = "\
        # exit: 1\n\
        {\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"auth-403-sess\",\"model\":\"claude-sonnet-4-6\"}\n\
        {\"type\":\"result\",\"subtype\":\"error\",\"is_error\":true,\"api_error_status\":403,\"api_error_type\":\"permission_error\",\"result\":\"403 Forbidden\"}\n";
    fs::write(bin_dir.join("claude.fixture-stream.jsonl"), stream_403).unwrap();

    let p403 = service
        .create_pulsation(CreatePulsationRequest {
            project_id: t.project_id.clone(),
            feature_name: "G3 403 Feature".into(),
        })
        .unwrap()
        .pulsation;

    run_supervisor_until(&rt, &service, || {
        !service
            .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
                project_id: t.project_id.clone(),
            })
            .unwrap()
            .snapshot
            .cli_alerts
            .is_empty()
    });

    let snap403 = service
        .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
            project_id: t.project_id.clone(),
        })
        .unwrap()
        .snapshot;
    let perm_denied = snap403.cli_alerts.iter().find(|a| {
        matches!(
            a,
            CliFailureAlert::PermissionDenied {
                execution_id,
                account_label,
                message,
                ..
            } if execution_id == &p403.id
                && account_label == "Work"
                && message.contains("HTTP 403")
                && !message.contains("Login expired")
        )
    });
    assert!(
        perm_denied.is_some(),
        "G3: 403 must emit distinct PermissionDenied alert (got {:?})",
        snap403.cli_alerts
    );
}

#[test]
fn g3_real_cli_context_full_shrinks_package_with_new_hash_and_stops_when_irreducible() {
    let t = TestEnv::new("G3 Context Full");
    let service = t.service.clone();

    let stream_ctx = "\
        # exit: 1\n\
        {\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"ctx-full-sess\",\"model\":\"claude-sonnet-4-6\"}\n\
        {\"type\":\"result\",\"subtype\":\"error\",\"is_error\":true,\"api_error_type\":\"context_length_exceeded\",\"result\":\"prompt is too long: 210000 tokens > 200000 maximum\"}\n";
    install_all_fake_clis(&t.env.data_dir().join("g3-ctx-bin"), stream_ctx);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let terminals = rt.block_on(async {
        let term = Arc::new(
            TerminalService::new(
                service.database_path(),
                tokio::runtime::Handle::current(),
                Arc::new(CollectSink::default()),
            )
            .expect("init terminals"),
        );
        let _ = term.refresh_discovery().await;
        term
    });
    service.attach_terminal_service(terminals.clone());
    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::IntakeRouter,
        AgentExecutionMode::CliProcess,
        CliBackend::Claude,
        Some("claude-sonnet-4-6"),
    );

    let pulse = service
        .create_pulsation(CreatePulsationRequest {
            project_id: t.project_id.clone(),
            feature_name: "G3 Context Full Feature".into(),
        })
        .unwrap()
        .pulsation;

    // Persist a realistic multi-snippet context package as produced for the stage.
    let pkg = sample_shrinkable_context_package(&t.project_id, &pulse.id);
    {
        let db = rusqlite::Connection::open(service.database_path()).unwrap();
        db.execute(
            "INSERT INTO runtime_settings(key,value,updated_at) VALUES(?1,?2,?3)",
            params![
                format!("stage.context_package.{}", pulse.id),
                serde_json::to_string(&pkg).unwrap(),
                t.clock.now().to_rfc3339()
            ],
        )
        .unwrap();
    }

    run_supervisor_until(&rt, &service, || {
        !service
            .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
                project_id: t.project_id.clone(),
            })
            .unwrap()
            .snapshot
            .cli_alerts
            .is_empty()
    });

    // 1. Alert offers "Retry with smaller context".
    let snap = service
        .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
            project_id: t.project_id.clone(),
        })
        .unwrap()
        .snapshot;
    assert!(
        snap.cli_alerts.iter().any(|a| matches!(
            a,
            CliFailureAlert::ContextFull {
                execution_id,
                can_retry_with_smaller_context: true,
                irreducible_reason: None,
                ..
            } if execution_id == &pulse.id
        )),
        "G3: cli_context_full with shrinkable package must offer retry (got {:?})",
        snap.cli_alerts
    );

    // 2. Clicking "Retry with smaller context" shrinks strictly with a new SHA-256 hash and requeues!
    let outcome = service
        .retry_with_smaller_context(&pulse.id)
        .expect("retry_with_smaller_context");
    match outcome {
        RetrySmallerContextOutcome::Requeued {
            previous_chars,
            new_chars,
            previous_hash,
            new_hash,
            removed_items,
        } => {
            assert!(
                new_chars < previous_chars,
                "Shrunk package must be strictly smaller ({new_chars} < {previous_chars})"
            );
            assert_ne!(
                new_hash, previous_hash,
                "Shrunk package must have a different SHA-256 hash"
            );
            assert!(!removed_items.is_empty());
        }
        other => panic!("Expected Requeued, got {:?}", other),
    }

    // 3. Repeated shrinking eventually reaches Irreducible: option is NOT offered and reason is set.
    let mut reached_irreducible = false;
    for _ in 0..12 {
        match service.retry_with_smaller_context(&pulse.id).unwrap() {
            RetrySmallerContextOutcome::Requeued { .. } => {}
            RetrySmallerContextOutcome::Irreducible { message, .. } => {
                assert!(message.contains("cannot be reduced"));
                reached_irreducible = true;
                break;
            }
        }
    }
    assert!(
        reached_irreducible,
        "Package must eventually become irreducible"
    );
    let snap_irr = service
        .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
            project_id: t.project_id.clone(),
        })
        .unwrap()
        .snapshot;
    assert!(
        snap_irr.cli_alerts.iter().any(|a| matches!(
            a,
            CliFailureAlert::ContextFull {
                execution_id,
                can_retry_with_smaller_context: false,
                irreducible_reason: Some(_),
                ..
            } if execution_id == &pulse.id
        )),
        "G3: Irreducible context_full alert must disable retry option and explain why (got {:?})",
        snap_irr.cli_alerts
    );
}

#[test]
fn g3_quota_alert_lists_project_reserves_first_marks_shared_quota_and_offers_switch_account_only_when_permitted()
 {
    let t = TestEnv::new("G3 Quota Reserves & Switch Account");
    let service = t.service.clone();

    let reset_unix = t.clock.now().timestamp() + 3600;
    let stream = format!(
        "# exit: 1\n\
         {{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"reserves-sess\",\"model\":\"claude-sonnet-4-6\"}}\n\
         {{\"type\":\"rate_limit_event\",\"rate_limit_info\":{{\"status\":\"rejected\",\"rateLimitType\":\"five_hour\",\"resetsAt\":{reset_unix}}},\"session_id\":\"reserves-sess\"}}\n\
         {{\"type\":\"result\",\"subtype\":\"error\",\"is_error\":true,\"result\":\"Quota exhausted\",\"session_id\":\"reserves-sess\"}}\n"
    );
    install_all_fake_clis(&t.env.data_dir().join("g3-reserves-bin"), &stream);

    // Configure project-allowed models and reserves with automatic fallback DISABLED (`enabled: false`):
    // - Reserve 1: Claude Sonnet 4.6 (same Claude account -> shares_exhausted_quota = true)
    // - Reserve 2: Codex gpt-5.4 (different CLI -> shares_exhausted_quota = false)
    service
        .set_project_allowed_models(
            &t.project_id,
            &[
                (CliBackend::Claude, "claude-sonnet-4-6".into()),
                (CliBackend::Codex, "gpt-5.4".into()),
            ],
        )
        .unwrap();
    service
        .set_agent_fallback_config(
            &t.project_id,
            DEFAULT_PIPELINE_ID,
            AgentRole::IntakeRouter.as_str(),
            &AgentFallbackConfigV1 {
                enabled: false,
                reserves: vec![
                    AgentFallbackReserveV1 {
                        backend: "claude".into(),
                        model: "claude-sonnet-4-6".into(),
                    },
                    AgentFallbackReserveV1 {
                        backend: "codex".into(),
                        model: "gpt-5.4".into(),
                    },
                ],
            },
        )
        .unwrap();
    // Register a second Claude account ("Backup") without permitting it on the project yet:
    // "Switch to account Backup" must NOT be offered until the project permits it (`I27`, `G3`).
    let backup = service
        .register_extra_cli_account(CliBackend::Claude, "Backup")
        .expect("register Backup account");

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let terminals = rt.block_on(async {
        let term = Arc::new(
            TerminalService::new(
                service.database_path(),
                tokio::runtime::Handle::current(),
                Arc::new(CollectSink::default()),
            )
            .expect("init terminals"),
        );
        let _ = term.refresh_discovery().await;
        term
    });
    service.attach_terminal_service(terminals.clone());
    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::IntakeRouter,
        AgentExecutionMode::CliProcess,
        CliBackend::Claude,
        Some("claude-sonnet-4-6"),
    );

    let pulse = service
        .create_pulsation(CreatePulsationRequest {
            project_id: t.project_id.clone(),
            feature_name: "G3 Reserves Feature".into(),
        })
        .unwrap()
        .pulsation;

    run_supervisor_until(&rt, &service, || {
        !service
            .list_quota_wait_states(Some(&t.project_id))
            .unwrap()
            .is_empty()
    });

    let snap = service
        .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
            project_id: t.project_id.clone(),
        })
        .unwrap()
        .snapshot;
    let wait = &snap.quota_waits[0];
    let alert = wait
        .alert
        .as_ref()
        .expect("G3: quota wait snapshot must carry QuotaFailureAlert even when fallback is off");
    assert_eq!(alert.reserve_options.len(), 2);
    assert_eq!(alert.reserve_options[0].backend, CliBackend::Claude);
    assert!(
        alert.reserve_options[0].shares_exhausted_quota,
        "Reserve sharing exhausted Claude account must be marked shares_exhausted_quota=true"
    );
    assert_eq!(alert.reserve_options[1].backend, CliBackend::Codex);
    assert!(
        !alert.reserve_options[1].shares_exhausted_quota,
        "Reserve on Codex must be marked shares_exhausted_quota=false"
    );
    assert!(
        alert.account_switch_options.is_empty(),
        "G3: 'Switch to account' must stay empty when project has not permitted another account (got {:?})",
        alert.account_switch_options
    );

    // Now explicitly permit "Backup" on the project -> human-only "Switch to account Backup" appears!
    service
        .set_project_permitted_cli_accounts(
            &t.project_id,
            CliBackend::Claude,
            std::slice::from_ref(&backup.id),
        )
        .expect("permit Backup account on project");
    let snap_permitted = service
        .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
            project_id: t.project_id.clone(),
        })
        .unwrap()
        .snapshot;
    let alert_permitted = snap_permitted.quota_waits[0]
        .alert
        .as_ref()
        .expect("rebuilt alert");
    assert!(
        alert_permitted
            .account_switch_options
            .iter()
            .any(|opt| opt.display_text == "Switch to account Backup"),
        "G3: human-only 'Switch to account Backup' must be offered once permitted (got {:?})",
        alert_permitted.account_switch_options
    );
    // Zero automatic account rotation (N107): project stays bound to Primary!
    let bound = service
        .resolve_project_cli_account(&t.project_id, CliBackend::Claude)
        .unwrap();
    assert_eq!(bound.account_id, "primary");
    let _ = pulse;
}

// =============================================================================
// GROUP 3 — G6, G7, G8 (Pending RAM Reservations, Custom Origin V95, View TTL)
// =============================================================================

#[test]
fn g6_burst_admission_respects_pending_ram_reservations_and_avoids_double_counting() {
    let t = TestEnv::new("G6 RAM Burst");
    let service = t.service.clone();

    // 16 GiB total RAM (10% reserve = 1,638 MiB), 4 GiB free (4,096 MiB) -> 2,457 MiB headroom!
    // At 384 MiB default CLI weight, at most floor(2457 / 384) = 6 executions may be admitted in a burst!
    let probe = Arc::new(FakeProbe::new(16, 4));
    service
        .host()
        .resources()
        .set_probe(probe.clone() as Arc<dyn NativeResourceProbe>);

    // Queue 30 pending pulsations across 30 projects so per-project main-slot locking doesn't serialize them.
    for idx in 0..30 {
        let ws = t.env.workspace_dir().join(format!("g6-proj-{idx}"));
        fs::create_dir_all(&ws).expect("create project dir");
        let proj = service
            .create_project(CreateProjectRequest {
                workspace_path: ws.to_string_lossy().into_owned(),
                name: Some(format!("G6 Project {idx}")),
            })
            .expect("create project")
            .project;
        service
            .create_pulsation(CreatePulsationRequest {
                project_id: proj.id,
                feature_name: format!("G6 Feature {idx}"),
            })
            .expect("create pulsation");
    }

    let mut admitted = Vec::new();
    while let Some((job, _cancel)) = service
        .claim_next_pending_job()
        .expect("claim_next_pending_job")
    {
        admitted.push(job);
    }

    let reserve_bytes = (16 * GIB * 10) / 100;
    let max_allowed = ((4 * GIB - reserve_bytes) / (384 * MIB)) as usize;
    assert_eq!(max_allowed, 6);
    assert_eq!(
        admitted.len(),
        max_allowed,
        "G6: burst admission with 4 GiB free (reserve {} MiB, weight 384 MiB) MUST admit exactly {} CLIs, got {}",
        reserve_bytes / MIB,
        max_allowed,
        admitted.len()
    );

    // Phase 2 (no double-counting): once those 6 Job Objects appear in live probe measurements
    // and system available RAM drops accordingly, their pending reservations are retired instead
    // of being counted twice. Give room for 1 more 384 MiB CLI above reserve and confirm a 7th
    // candidate IS admitted!
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let (mut dummy_child, dummy_job) = rt.block_on(async {
        #[cfg(windows)]
        let mut cmd = {
            let mut c = tokio::process::Command::new("cmd.exe");
            c.args(["/C", "exit 0"]);
            c
        };
        #[cfg(not(windows))]
        let mut cmd = tokio::process::Command::new("true");
        ProcessTreeJob::spawn(&mut cmd).expect("spawn harmless ProcessTreeJob")
    });
    let _ = rt.block_on(dummy_child.wait());
    let shared_tree_job = Arc::new(dummy_job);

    let mut job_owners = Vec::new();
    for (idx, job) in admitted.iter().enumerate() {
        let pulse_id = job.pulsation_id.clone().expect("pulsation id");
        let owner_id = format!("g6-live-{idx}");
        service.register_tracked_job(ikore_core::host::resources::TrackedJobRegistration {
            owner_id: owner_id.clone(),
            label: format!("G6 live {idx}"),
            project_id: t.project_id.clone(),
            execution_id: pulse_id.clone(),
            agent_id: None,
            identity: ikore_core::terminals::ProcessIdentity {
                pid: 1000 + idx as u32,
                creation_time_100ns: 1,
                execution_id: pulse_id,
                agent_id: None,
            },
            job: Arc::clone(&shared_tree_job),
            background: false,
        });
        job_owners.push(owner_id);
    }
    probe.set_job_sample(JobLightSample {
        active_processes: 1,
        working_set_bytes: 384 * MIB,
        private_bytes: 384 * MIB,
        ..JobLightSample::default()
    });
    // Free RAM = reserve + 500 MiB -> room for exactly 1 more 384 MiB CLI.
    // If the 6 pending reservations (2,304 MiB) were double-counted, this claim would wrongly fail!
    probe.set_available_bytes(reserve_bytes + 500 * MIB);
    let seventh = service
        .claim_next_pending_job()
        .expect("claim 7th after probe measures first 6");
    assert!(
        seventh.is_some(),
        "G6: once Job Objects are measured, pending reservations MUST clear (no double-counting)"
    );
    // An 8th candidate must now be blocked because the 7th holds a pending 384 MiB reservation!
    assert!(
        service
            .claim_next_pending_job()
            .expect("claim 8th blocked by 7th reservation")
            .is_none(),
        "G6: 7th unmeasured reservation must block an 8th claim with only 500 MiB headroom"
    );

    // Phase 3 (live peak > idle weight): if live Job Objects report 900 MiB (> 384 MiB static
    // idle weight), admission uses max(static_weight, live_peak) = 900 MiB.
    // First advance clock past the 15 s grace window so the 7th unmeasured reservation expires.
    t.clock.advance(chrono::Duration::seconds(16));
    probe.set_job_sample(JobLightSample {
        active_processes: 1,
        working_set_bytes: 900 * MIB,
        private_bytes: 900 * MIB,
        ..JobLightSample::default()
    });
    // 600 MiB headroom above reserve: enough for static 384 MiB, NOT enough for live 900 MiB peak!
    probe.set_available_bytes(reserve_bytes + 600 * MIB);
    assert!(
        service
            .claim_next_pending_job()
            .expect("live peak RAM override")
            .is_none(),
        "G6: live Job Object peak (900 MiB) > idle weight (384 MiB) must block 600 MiB headroom"
    );

    // Phase 4 (counted manual execution also reserves pending RAM until guard drops):
    for owner_id in job_owners {
        service.unregister_tracked_job(&owner_id);
    }
    probe.set_job_sample(JobLightSample::default());
    // 500 MiB headroom: enough for 1 automatic CLI when no manual run holds pending RAM.
    probe.set_available_bytes(reserve_bytes + 500 * MIB);
    let manual_guard = service
        .admit_manual_execution(&t.project_id, "manual-g6-run", None)
        .expect("admit manual execution");
    assert!(
        service
            .claim_next_pending_job()
            .expect("blocked while manual run reserves RAM")
            .is_none(),
        "G6: counted manual execution must also reserve pending RAM against automatic claims"
    );
    drop(manual_guard);
    assert!(
        service
            .claim_next_pending_job()
            .expect("admitted once manual reservation drops")
            .is_some(),
        "G6: dropping manual execution guard must immediately release its pending RAM reservation"
    );
}

#[test]
fn g7_v95_migration_and_background_ecoqos_respect_origin_and_always_foreground() {
    let t = TestEnv::new("G7 V95 and EcoQoS");
    let service = t.service.clone();

    // Additive V95 migration must keep PRAGMA user_version = 1 (Layer 1A schema policy).
    let db = rusqlite::Connection::open(service.database_path()).expect("db conn");
    let user_version: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("read user_version");
    assert_eq!(
        user_version, 1,
        "G7: additive V95 must keep user_version = 1"
    );

    // Verify background_control_for_run applies EcoQoS ONLY to true background work:
    let make_run = |origin: ikore_core::terminals::ExecutionOrigin,
                    slot: ikore_core::terminals::SessionSlot,
                    role: Option<AgentRole>| {
        ikore_core::terminals::TerminalRun {
            id: "run-g7".to_owned(),
            slot_id: "slot-g7".to_owned(),
            project_id: t.project_id.clone(),
            slot,
            agent_role: role,
            origin,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: Some(CliBackend::Claude),
            model: Some("haiku".to_owned()),
            requested_model_profile: None,
            model_source: CliModelSelectionSource::Default,
            observed_model: None,
            native_session_id: None,
            pulsation_id: None,
            job_id: None,
            agent_run_id: None,
            llm_execution_id: None,
            status: ikore_core::terminals::TerminalRunStatus::Running,
            exit_code: None,
            error_code: None,
            error_message: None,
            created_at: "2026-12-16T10:00:00Z".to_owned(),
            started_at: None,
            finished_at: None,
            updated_at: "2026-12-16T10:00:00Z".to_owned(),
            deadline_at: None,
            termination_reason: None,
            output_bytes: 0,
            event_count: 0,
            workspace_snapshot_hash: None,
            launch_identity_sha256: None,
            detected_cli_version: None,
            adapter_contract_version: 1,
            parent_run_id: None,
            continuation_reason: None,
            session_fingerprint: None,
            observation_trial_id: None,
        }
    };
    let db_path = service.database_path();
    let custom_run = make_run(
        ikore_core::terminals::ExecutionOrigin::Automation,
        ikore_core::terminals::SessionSlot::Automation {
            id: "pipe-step".to_owned(),
        },
        None,
    );
    // Developer-triggered or alwaysForeground custom pipeline -> NO EcoQoS!
    assert!(
        ikore_core::terminals::background_control_for_run(db_path, &custom_run, Some(false))
            .expect("developer custom pipeline")
            .is_none(),
        "G7: developer-triggered or alwaysForeground custom pipeline MUST NOT receive EcoQoS"
    );
    // Event/scheduled background custom pipeline -> EcoQoS applied!
    assert!(
        ikore_core::terminals::background_control_for_run(db_path, &custom_run, Some(true))
            .expect("background custom pipeline")
            .is_some(),
        "G7: background custom pipeline MUST receive EcoQoS"
    );
    // Learning agent -> EcoQoS applied!
    let learning_run = make_run(
        ikore_core::terminals::ExecutionOrigin::Learning,
        ikore_core::terminals::SessionSlot::Canonical {
            agent_role: AgentRole::LearningAgent,
        },
        Some(AgentRole::LearningAgent),
    );
    assert!(
        ikore_core::terminals::background_control_for_run(db_path, &learning_run, None)
            .expect("learning run")
            .is_some(),
        "G7: LearningAgent background job MUST receive EcoQoS"
    );
    // Developer stage job -> NO EcoQoS!
    let dev_stage_run = make_run(
        ikore_core::terminals::ExecutionOrigin::Pipeline,
        ikore_core::terminals::SessionSlot::Canonical {
            agent_role: AgentRole::BackendAgent,
        },
        Some(AgentRole::BackendAgent),
    );
    assert!(
        ikore_core::terminals::background_control_for_run(db_path, &dev_stage_run, None)
            .expect("developer stage run")
            .is_none(),
        "G7: developer stage run MUST NOT receive EcoQoS"
    );
}

#[test]
fn g8_viewing_execution_expires_on_manual_clock_and_renews_on_touch() {
    let t = TestEnv::new("G8 Viewing TTL");
    let service = t.service.clone();

    // Two pulsations on separate projects, both queued as background so viewing priority decides.
    let ws2 = t.env.workspace_dir().join("g8-proj-2");
    fs::create_dir_all(&ws2).expect("create ws2");
    let proj2 = service
        .create_project(CreateProjectRequest {
            workspace_path: ws2.to_string_lossy().into_owned(),
            name: Some("G8 Project 2".to_owned()),
        })
        .expect("create proj2")
        .project;
    let _p1 = service
        .create_pulsation(CreatePulsationRequest {
            project_id: t.project_id.clone(),
            feature_name: "G8 Older".to_owned(),
        })
        .expect("create p1")
        .pulsation;
    t.clock.advance(chrono::Duration::seconds(1));
    let p2 = service
        .create_pulsation(CreatePulsationRequest {
            project_id: proj2.id.clone(),
            feature_name: "G8 Newer".to_owned(),
        })
        .expect("create p2")
        .pulsation;

    // Mark p2 as viewed, advance 20 s (< 30 s default TTL), renew, advance another 20 s (40 s total,
    // 20 s since renewal) -> MUST stay active!
    service.set_viewing_execution(Some(p2.id.clone()));
    assert_eq!(service.viewing_execution().as_deref(), Some(p2.id.as_str()));
    t.clock.advance(chrono::Duration::seconds(20));
    assert_eq!(
        service.viewing_execution().as_deref(),
        Some(p2.id.as_str()),
        "G8: viewing signal must stay active before 30 s TTL"
    );
    service.set_viewing_execution(Some(p2.id.clone()));
    t.clock.advance(chrono::Duration::seconds(20));
    assert_eq!(
        service.viewing_execution().as_deref(),
        Some(p2.id.as_str()),
        "G8: renewing viewing signal must extend TTL"
    );

    // While viewing p2 is fresh, p2 MUST be claimed ahead of older p1!
    let mut limits = service.host().limits();
    limits.max_concurrent_clis = 1;
    service.update_host_limits(limits).expect("cap = 1");
    let (claimed, _cancel) = service
        .claim_next_pending_job()
        .expect("claim while viewing p2")
        .expect("one job claimed");
    assert_eq!(
        claimed.pulsation_id.as_deref(),
        Some(p2.id.as_str()),
        "G8: fresh viewing signal must promote p2 ahead of older p1"
    );

    // Now advance 31 s without renewing -> viewing signal MUST expire to None!
    t.clock.advance(chrono::Duration::seconds(31));
    assert_eq!(
        service.viewing_execution(),
        None,
        "G8: viewing signal MUST expire after 30 s TTL without renewal"
    );
}

// =============================================================================
// GROUP 4 — G9, G10, G11 (Live Timed Recording, Bounded Timeline, BG FTS5)
// =============================================================================

#[test]
fn g9_live_cli_fixture_run_writes_redacted_timed_recording_and_enforces_per_run_cap() {
    let t = TestEnv::new("G9 Live Recording");
    let service = t.service.clone();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let sink = Arc::new(CollectSink::default());
    let terminals = Arc::new(
        TerminalService::new(service.database_path(), rt.handle().clone(), sink)
            .expect("terminal service"),
    );
    service.attach_terminal_service(Arc::clone(&terminals));

    let secret = "sk-ant-api03-g9-live-secret-99887766554433221100AA";
    let bin_dir = t.env.data_dir().join("g9-fake-bin");
    let stream = format!(
        "# stderr:g9 stderr diagnostic token={secret}\n\
         {{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"g9-rec-sess\",\"model\":\"claude-haiku-4-5-20251001\"}}\n\
         {{\"type\":\"assistant\",\"message\":{{\"id\":\"g9-m1\",\"model\":\"claude-haiku-4-5-20251001\",\"content\":[{{\"type\":\"text\",\"text\":\"hello live recording token={secret}\"}}]}}}}\n\
         {{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"hello live recording\"}}\n"
    );
    install_all_fake_clis(&bin_dir, &stream);
    let _ = rt.block_on(terminals.refresh_discovery());

    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::BackendAgent,
        AgentExecutionMode::CliProcess,
        CliBackend::Claude,
        Some("claude-haiku-4-5-20251001"),
    );

    let wait_terminal = |run_id: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let current = terminals
                .repository()
                .get_run(run_id)
                .expect("get terminal run");
            if current.status.is_terminal() {
                return current;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "G9 cli_fixture run {run_id} timed out"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    };

    // 1. Real cli_fixture run writes stream.cast, seek.idx, and prompt.txt with planted secret redacted.
    let run1 = rt
        .block_on(
            terminals.start_manual(ikore_core::terminals::StartManualRunRequest {
                project_id: t.project_id.clone(),
                agent_role: AgentRole::BackendAgent,
                prompt: format!("Inspect codebase with {secret}"),
            }),
        )
        .expect("start manual run 1");
    let done1 = wait_terminal(&run1.id);
    assert_eq!(
        done1.status,
        ikore_core::terminals::TerminalRunStatus::Completed,
        "manual run 1 should complete cleanly (err: {:?})",
        done1.error_message
    );

    let rec_dir1 = service.run_recording_dir(&run1.id).expect("rec dir 1");
    assert!(
        rec_dir1
            .join(ikore_core::terminals::RECORDING_CAST_FILE)
            .exists(),
        "G9: real cli_fixture run MUST produce stream.cast at {:?}",
        rec_dir1
    );
    assert!(
        rec_dir1
            .join(ikore_core::terminals::RECORDING_SEEK_INDEX_FILE)
            .exists(),
        "G9: real cli_fixture run MUST produce seek.idx"
    );
    assert!(
        rec_dir1
            .join(ikore_core::terminals::RECORDING_PROMPT_FILE)
            .exists(),
        "G9: real cli_fixture run MUST produce prompt.txt"
    );

    let reader1 = service
        .open_run_recording_reader(&run1.id)
        .expect("open reader 1")
        .expect("recording exists");
    let header1 = reader1.read_header().expect("read header 1");
    assert_eq!(header1.version, 2);
    assert_eq!(header1.run_id, run1.id);
    let prompt1 = reader1
        .read_prompt()
        .expect("read prompt 1")
        .expect("prompt present");
    assert!(
        prompt1.contains("Inspect codebase with"),
        "prompt.txt must contain the sent prompt"
    );
    assert!(
        !prompt1.contains(secret),
        "G9: planted secret MUST be redacted in prompt.txt"
    );
    let frames1 = reader1.read_all_frames().expect("read frames 1");
    assert!(
        frames1.iter().any(
            |f| f.stream == ikore_core::terminals::RecordedStream::Stdout
                && f.text.contains("hello live recording")
        ),
        "G9: stdout frames must be recorded in stream.cast"
    );
    assert!(
        frames1.iter().any(
            |f| f.stream == ikore_core::terminals::RecordedStream::Stderr
                && f.text.contains("g9 stderr diagnostic")
        ),
        "G9: stderr frames must be recorded in stream.cast"
    );
    for frame in &frames1 {
        assert!(
            !frame.text.contains(secret),
            "G9: planted secret MUST be redacted in stream.cast frame"
        );
    }
    assert!(
        !reader1.read_seek_index().expect("seek idx 1").is_empty(),
        "G9: seek.idx must have entries for recorded frames"
    );

    // 2. Killing/cancelling a live cli_fixture mid-run leaves a readable partial recording!
    t.clock.advance(chrono::Duration::seconds(10));
    let hang_stream = "# stderr:partial stderr before kill\n\
        {\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"g9-hang-sess\",\"model\":\"claude-haiku-4-5-20251001\"}\n\
        {\"type\":\"assistant\",\"message\":{\"id\":\"g9-hang-1\",\"model\":\"claude-haiku-4-5-20251001\",\"content\":[{\"type\":\"text\",\"text\":\"partial stdout before kill\"}]}}\n\
        # hang\n";
    fs::write(bin_dir.join("claude.fixture-stream.jsonl"), hang_stream).expect("write hang stream");
    let run_hang = rt
        .block_on(
            terminals.start_manual(ikore_core::terminals::StartManualRunRequest {
                project_id: t.project_id.clone(),
                agent_role: AgentRole::BackendAgent,
                prompt: "Run that will be killed mid-stream".to_owned(),
            }),
        )
        .expect("start hang run");
    // Wait until the recording file has received at least the header + partial bytes before cancelling.
    let rec_dir_hang = service
        .run_recording_dir(&run_hang.id)
        .expect("rec dir hang");
    let wait_output = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let events = terminals
            .repository()
            .list_events(&run_hang.id, 0, 50)
            .expect("list hang events");
        if events.iter().any(|e| e.content.contains("partial stdout"))
            || rec_dir_hang
                .join(ikore_core::terminals::RECORDING_CAST_FILE)
                .metadata()
                .is_ok_and(|m| m.len() > 120)
        {
            break;
        }
        assert!(
            std::time::Instant::now() < wait_output,
            "hang run did not emit partial output before cancel"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        terminals.cancel_run(&run_hang.id),
        "cancel mid-run cli_fixture"
    );
    let done_hang = wait_terminal(&run_hang.id);
    assert_eq!(
        done_hang.status,
        ikore_core::terminals::TerminalRunStatus::Cancelled
    );
    let reader_hang = service
        .open_run_recording_reader(&run_hang.id)
        .expect("open partial reader")
        .expect("partial recording exists after mid-run kill");
    assert_eq!(
        reader_hang.read_header().expect("partial header").version,
        2
    );
    assert!(
        reader_hang
            .read_prompt()
            .expect("partial prompt")
            .expect("prompt present")
            .contains("Run that will be killed mid-stream")
    );
    let partial_frames = reader_hang
        .read_all_frames()
        .expect("partial recording must remain readable after mid-run kill");
    assert!(
        !partial_frames.is_empty(),
        "G9: killed mid-run cli_fixture must leave readable partial frames"
    );

    // 3. Per-run recording ceiling (F28-Q36) on a REAL cli_fixture emitting > 1 MiB:
    // run still completes cleanly and recording halts at the cap with "recording truncated".
    t.clock.advance(chrono::Duration::seconds(10));
    let mut limits = service.host().limits();
    limits.max_recording_bytes_per_run = MIB; // 1 MiB editable cap
    service
        .update_host_limits(limits)
        .expect("set 1 MiB per-run recording cap");
    let heavy_stream = "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"g9-cap-sess\",\"model\":\"claude-haiku-4-5-20251001\"}\n\
         # repeat:220:8192\n\
         {\"type\":\"result\",\"subtype\":\"success\",\"result\":\"capped ok\"}\n";
    fs::write(bin_dir.join("claude.fixture-stream.jsonl"), heavy_stream)
        .expect("write heavy stream");
    let run_capped = rt
        .block_on(
            terminals.start_manual(ikore_core::terminals::StartManualRunRequest {
                project_id: t.project_id.clone(),
                agent_role: AgentRole::BackendAgent,
                prompt: "Run exceeding per-run recording ceiling".to_owned(),
            }),
        )
        .expect("start capped run");
    let done_capped = wait_terminal(&run_capped.id);
    assert_eq!(
        done_capped.status,
        ikore_core::terminals::TerminalRunStatus::Completed,
        "G9: hitting the per-run recording cap MUST NEVER fail the CLI run"
    );
    let reader_capped = service
        .open_run_recording_reader(&run_capped.id)
        .expect("open capped reader")
        .expect("capped recording exists");
    let capped_frames = reader_capped.read_all_frames().expect("read capped frames");
    assert!(
        capped_frames
            .iter()
            .any(|f| f.text.contains("recording truncated")),
        "G9: capped live recording MUST contain 'recording truncated' marker"
    );
    let capped_bytes = reader_capped.total_bytes().expect("capped bytes");
    assert!(
        capped_bytes <= MIB + 64 * 1024,
        "G9: capped recording must stay near 1 MiB limit, got {capped_bytes} bytes"
    );

    // 4. 200 MB streaming output through TimedRecordingWriter stays O(1) memory and stops at cap.
    let big_dir = t.env.data_dir().join("g9-200mb-cap-check");
    let mut big_writer = ikore_core::terminals::TimedRecordingWriter::create_with_cap(
        &big_dir,
        "run-200mb",
        t.clock.now().timestamp(),
        120,
        40,
        Some(2 * MIB),
    )
    .expect("create 200mb capped writer");
    let chunk_64k = "A".repeat(64 * 1024);
    let mut total_fed = 0u64;
    for step in 0..3_200u64 {
        let _ = big_writer
            .append_frame_capped(
                step,
                ikore_core::terminals::RecordedStream::Stdout,
                &chunk_64k,
                |s| Ok(s.to_owned()),
            )
            .expect("append capped 64k chunk");
        total_fed += chunk_64k.len() as u64;
    }
    assert_eq!(total_fed, 200 * MIB);
    assert!(big_writer.is_truncated());
    big_writer.close().expect("close 200mb writer");
    let big_reader = ikore_core::terminals::TimedRecordingReader::open(&big_dir);
    assert!(big_reader.total_bytes().expect("200mb total bytes") <= 2 * MIB + 16 * 1024);
    assert!(
        big_reader
            .read_all_frames()
            .expect("read 200mb frames")
            .last()
            .is_some_and(|f| f.text.contains("recording truncated"))
    );

    // 5. LRU eviction removes the oldest whole recording dir and NEVER evicts an active leased dir.
    t.clock.advance(chrono::Duration::seconds(60));
    let mut active_session = service
        .start_run_recording(&t.project_id, "pipe-g9", "active-leased-run", 120, 40)
        .expect("start leased recording");
    active_session
        .write_prompt("active leased prompt")
        .expect("write leased prompt");
    for idx in 0..10u64 {
        active_session
            .append_at_ms(
                idx * 10,
                ikore_core::terminals::RecordedStream::Stdout,
                &"Z".repeat(64 * 1024),
            )
            .expect("write leased data");
    }
    active_session.flush().expect("flush leased recording");
    let active_dir = active_session.dir().to_path_buf();

    // Shrink cache cap to 800 KiB so oldest idle dirs (rec_dir1, rec_dir_hang, run_capped ~1 MiB)
    // must be evicted whole, while `active_dir` (~640 KiB, leased) MUST stay untouched!
    let mut tight = service.host().limits();
    tight.cache_bytes = 800 * 1024;
    service
        .update_host_limits(tight)
        .expect("tighten cache cap for LRU test");
    service
        .enforce_cache_budget()
        .expect("enforce cache budget with active lease");

    assert!(
        !rec_dir1.exists(),
        "G9: oldest idle recording directory MUST be evicted whole when over cache cap"
    );
    assert!(
        active_dir.exists()
            && active_dir
                .join(ikore_core::terminals::RECORDING_CAST_FILE)
                .exists(),
        "G9: active leased recording directory MUST NEVER be evicted while in use"
    );
    drop(active_session);
}

#[test]
fn g9_real_cli_fixture_recording_size_measurement_profiles() {
    let t = TestEnv::new("G9 Real Measurement");
    let service = t.service.clone();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let terminals = Arc::new(
        TerminalService::new(
            service.database_path(),
            rt.handle().clone(),
            Arc::new(CollectSink::default()),
        )
        .expect("terminal service"),
    );
    service.attach_terminal_service(Arc::clone(&terminals));
    let bin_dir = t.env.data_dir().join("g9-measure-bin");
    install_all_fake_clis(&bin_dir, "");
    let _ = rt.block_on(terminals.refresh_discovery());
    configure_role_cli(
        &terminals,
        &t.project_id,
        AgentRole::BackendAgent,
        AgentExecutionMode::CliProcess,
        CliBackend::Claude,
        Some("claude-haiku-4-5-20251001"),
    );

    let run_profile = |name: &str,
                       prompt_bytes: usize,
                       repeat_count: usize,
                       payload_bytes: usize| {
        let stream = format!(
            "{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"m-{name}\",\"model\":\"claude-haiku-4-5-20251001\"}}\n\
             # repeat:{repeat_count}:{payload_bytes}\n\
             {{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"done-{name}\"}}\n"
        );
        fs::write(bin_dir.join("claude.fixture-stream.jsonl"), stream).expect("write profile");
        let run = rt
            .block_on(
                terminals.start_manual(ikore_core::terminals::StartManualRunRequest {
                    project_id: t.project_id.clone(),
                    agent_role: AgentRole::BackendAgent,
                    prompt: format!("profile-{name}:{}", "p".repeat(prompt_bytes)),
                }),
            )
            .expect("start profile run");
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let cur = terminals.repository().get_run(&run.id).expect("get run");
            if cur.status.is_terminal() {
                assert_eq!(
                    cur.status,
                    ikore_core::terminals::TerminalRunStatus::Completed
                );
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
        let dir = service.run_recording_dir(&run.id).expect("dir");
        let cast_bytes = dir
            .join(ikore_core::terminals::RECORDING_CAST_FILE)
            .metadata()
            .expect("cast meta")
            .len();
        let seek_bytes = dir
            .join(ikore_core::terminals::RECORDING_SEEK_INDEX_FILE)
            .metadata()
            .expect("seek meta")
            .len();
        let prompt_file_bytes = dir
            .join(ikore_core::terminals::RECORDING_PROMPT_FILE)
            .metadata()
            .expect("prompt meta")
            .len();
        let total = cast_bytes + seek_bytes + prompt_file_bytes;
        println!(
            "G9_REAL_MEASURE profile={name} frames={repeat_count} payload_per_frame={payload_bytes} prompt_bytes={prompt_file_bytes} cast_bytes={cast_bytes} seek_bytes={seek_bytes} total_bytes={total}"
        );
        assert!(cast_bytes > 0 && seek_bytes > 0 && prompt_file_bytes >= prompt_bytes as u64);
        (cast_bytes, seek_bytes, prompt_file_bytes, total)
    };

    // Quiet: 60 status frames (44 B payload each) + 4 KiB prompt (1 full hour @ 1 frame/min).
    let quiet = run_profile("quiet", 4096, 60, 44);
    // Active: 3,600 frames (120 B payload each) + 32 KiB prompt (6 min window @ 10 frames/s -> ×10 for 1 hour).
    let active = run_profile("active", 32768, 3600, 120);
    // Runaway: 640 frames (16 KiB payload each, ~10 MiB raw) + 32 KiB prompt (10 s @ 1 MiB/s -> ×360 for 1 hour).
    let runaway = run_profile("runaway", 32768, 640, 16384);
    assert!(quiet.3 < active.3 && active.3 < runaway.3);
}

#[test]
fn g10_timeline_event_bounds_large_terminal_output_while_preserving_errors_and_redaction() {
    let t = TestEnv::new("G10 Bounded Timeline");
    let service = t.service.clone();
    let repo = ikore_core::terminals::TerminalRepository::new(service.database_path());
    repo.ensure_project_configs(&t.project_id, true)
        .expect("ensure canonical slots");
    let run = repo
        .create_run(ikore_core::terminals::CreateTerminalRunRequest {
            project_id: t.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            origin: ikore_core::terminals::ExecutionOrigin::Manual,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: Some(CliBackend::Claude),
            model: Some("haiku".to_owned()),
            pulsation_id: None,
            job_id: None,
            agent_run_id: None,
            llm_execution_id: None,
        })
        .expect("create run");

    let secret = "sk-ant-api03-g10-timeline-secret-11223344556677889900BB";
    // Emit 1 MiB across 16 x 64 KiB terminal events (the real chunk size of `TerminalRepository`),
    // placing a critical error line at byte 50 KiB inside chunk 14 (well beyond the 8 KiB prefix).
    let mut filler_chunk = String::with_capacity(64 * 1024);
    while filler_chunk.len() < 60 * 1024 {
        filler_chunk.push_str("compiling verbose crate target object line 0123456789abcdef\n");
    }
    for seq in 1..=16u64 {
        let content = if seq == 14 {
            let mut chunk = String::with_capacity(64 * 1024);
            chunk.push_str("start of build chunk 14\n");
            while chunk.len() < 50 * 1024 {
                chunk.push_str("compiling verbose crate target object line 0123456789abcdef\n");
            }
            chunk.push_str(&format!(
                "error[E0425]: cannot find value `needle_g10_symbol` in `src/auth/login.rs` token={secret}\n"
            ));
            while chunk.len() < 62 * 1024 {
                chunk.push_str("trailing filler line 0123456789abcdef0123456789abcdef\n");
            }
            chunk
        } else {
            filler_chunk.clone()
        };
        repo.append_event(
            &run.id,
            seq,
            ikore_core::terminals::TerminalEventKind::Stdout,
            Some("stdout"),
            &content,
        )
        .expect("append large event chunk");
    }

    let db = rusqlite::Connection::open(service.database_path()).expect("db conn");
    let rows: Vec<(i64, String)> = db
        .prepare(
            "SELECT LENGTH(CAST(payload_json AS BLOB)), payload_json
               FROM execution_timeline_events
              WHERE run_id = ?1
              ORDER BY id ASC",
        )
        .expect("prepare")
        .query_map([&run.id], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect");
    assert!(!rows.is_empty());

    let max_payload = rows.iter().map(|(len, _)| *len).max().unwrap_or(0);
    assert!(
        max_payload <= 16 * 1024,
        "G10: EVERY permanent execution_timeline_events.payload_json MUST be bounded (<= 16 KiB), got max {} bytes",
        max_payload
    );
    let combined: String = rows
        .iter()
        .map(|(_, p)| p.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        combined.contains("needle_g10_symbol"),
        "G10: error line at byte 900 KiB MUST be preserved in bounded timeline payload"
    );
    assert!(
        combined.contains("terminalEventId"),
        "G10: timeline payload must keep terminalEventId reference"
    );
    assert!(
        !combined.contains(secret),
        "G10: planted secret MUST stay redacted in timeline payload"
    );

    // FTS5 indexing finds the preserved error symbol & file path, and deterministic summary +
    // failure pattern aggregator continue to operate cleanly on bounded timeline events.
    service.sync_history_fts_incremental(100).expect("sync fts");
    let hit = service
        .search_history_fts(&ikore_core::host::history_fts::HistorySearchOptions::new(
            &t.project_id,
            "needle_g10_symbol",
        ))
        .expect("search preserved error");
    assert_eq!(
        hit.status,
        ikore_core::host::history_fts::HistorySearchStatus::Ready
    );
    assert!(
        !hit.hits.is_empty(),
        "G10: FTS5 search must still find the preserved error line"
    );
    let summary = service
        .summarize_execution_deterministic(&run.id)
        .expect("summarize execution");
    assert!(!summary.summary_line.is_empty());
    let _patterns = service
        .aggregate_failure_patterns(&t.project_id, 20)
        .expect("aggregate failure patterns");
}

#[test]
fn g11_supervisor_indexes_fts5_in_background_never_rebuilds_inline_and_resumes_cursor() {
    let t = TestEnv::new("G11 Background FTS5");
    let service = t.service.clone();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");

    let agent_id = ikore_contracts::identity::AgentId::try_new("g11-agent-1").expect("agent id");
    let append_ev = |svc: &PersistenceService, exec_id: &str, seq: u64, msg: &str| {
        svc.append_timeline_batch(
            &[ikore_core::host::timeline::TimelineEventInput {
                execution_id: exec_id.to_owned(),
                run_id: format!("run-{exec_id}"),
                project_id: t.project_id.clone(),
                agent_id: agent_id.clone(),
                agent_label_at_event: Some("G11 Indexer".to_owned()),
                sequence: seq,
                kind: ikore_core::host::timeline::TimelineEventKind::AssistantMessage,
                occurred_at: "2026-12-16T10:00:00Z".to_owned(),
                tokens: Default::default(),
                summary: msg.to_owned(),
                payload: serde_json::json!({ "text": msg }),
                identifiers: vec!["src/auth/login.rs".to_owned()],
            }],
            50,
        )
        .expect("append timeline event");
    };

    append_ev(
        &service,
        "exec-g11-1",
        1,
        "g11_first_token touched src/auth/login.rs",
    );
    let fts_path = service.history_fts_db_path().expect("fts path");
    assert!(!fts_path.exists());

    // 1. Before supervisor runs, search_history_fts MUST NOT rebuild inline!
    let pre = service
        .search_history_fts(&ikore_core::host::history_fts::HistorySearchOptions::new(
            &t.project_id,
            "g11_first_token",
        ))
        .expect("pre search");
    assert_eq!(
        pre.status,
        ikore_core::host::history_fts::HistorySearchStatus::Rebuilding,
        "G11: search_history_fts must report Rebuilding when cache is absent"
    );
    assert!(
        !fts_path.exists(),
        "G11: search_history_fts MUST NEVER synchronously create/rebuild the FTS5 DB inline"
    );

    // 2. Real supervisor background lane automatically indexes new timeline events!
    run_supervisor_until(&rt, &service, || {
        service
            .search_history_fts(&ikore_core::host::history_fts::HistorySearchOptions::new(
                &t.project_id,
                "g11_first_token",
            ))
            .is_ok_and(|res| {
                res.status == ikore_core::host::history_fts::HistorySearchStatus::Ready
                    && res.hits.len() == 1
            })
    });
    let ready = service
        .search_history_fts(&ikore_core::host::history_fts::HistorySearchOptions::new(
            &t.project_id,
            "g11_first_token",
        ))
        .expect("post supervisor search");
    assert_eq!(
        ready.status,
        ikore_core::host::history_fts::HistorySearchStatus::Ready
    );
    assert!(!ready.partial);
    assert_eq!(ready.hits.len(), 1);
    assert_eq!(ready.hits[0].execution_id, "exec-g11-1");

    // 3. Adding a new event before the next supervisor round makes search return `Partial` with
    // already-indexed hits (never blocking inline!).
    append_ev(
        &service,
        "exec-g11-2",
        1,
        "g11_second_token pending background index",
    );
    let partial = service
        .search_history_fts(&ikore_core::host::history_fts::HistorySearchOptions::new(
            &t.project_id,
            "g11_first_token",
        ))
        .expect("partial search");
    assert_eq!(
        partial.status,
        ikore_core::host::history_fts::HistorySearchStatus::Partial,
        "G11: lagging FTS5 index must return Partial with existing hits"
    );
    assert!(partial.partial);
    assert_eq!(partial.hits.len(), 1);

    // 4. Deleting the FTS5 file and letting the supervisor rebuild yields identical results!
    service
        .delete_history_fts_cache()
        .expect("delete fts cache");
    assert!(!fts_path.exists());
    let after_delete = service
        .search_history_fts(&ikore_core::host::history_fts::HistorySearchOptions::new(
            &t.project_id,
            "g11_second_token",
        ))
        .expect("search after delete");
    assert_eq!(
        after_delete.status,
        ikore_core::host::history_fts::HistorySearchStatus::Rebuilding
    );
    assert!(!fts_path.exists());

    run_supervisor_until(&rt, &service, || {
        service
            .search_history_fts(&ikore_core::host::history_fts::HistorySearchOptions::new(
                &t.project_id,
                "g11_second_token",
            ))
            .is_ok_and(|res| {
                res.status == ikore_core::host::history_fts::HistorySearchStatus::Ready
                    && res.hits.len() == 1
            })
    });
    let rebuilt_first = service
        .search_history_fts(&ikore_core::host::history_fts::HistorySearchOptions::new(
            &t.project_id,
            "g11_first_token",
        ))
        .expect("rebuilt first hit");
    assert_eq!(rebuilt_first.hits[0].event_id, ready.hits[0].event_id);

    // 5. Closing and restarting the app mid-indexing resumes cleanly from persisted `cursor_event_id`!
    service
        .delete_history_fts_cache()
        .expect("reset for cursor test");
    for idx in 3..=12u64 {
        append_ev(
            &service,
            &format!("exec-g11-{idx}"),
            1,
            &format!("g11_cursor_batch_token_{idx}"),
        );
    }
    // Index 1 batch of 5 events (out of 12 total) and simulate app close.
    let half = service
        .step_history_fts_background(1, 5)
        .expect("first partial batch");
    assert_eq!(half.indexed_events, 5);
    assert_eq!(half.batches_run, 1);
    let cursor_after_first = half.cursor_event_id;
    assert!(cursor_after_first > 0);
    drop(service);

    // Reopen a brand new PersistenceService on the same data_dir (app restart).
    let reopened = PersistenceService::initialize_with_dependencies(
        t.env.data_dir(),
        Arc::new(NullLlmSink),
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(FixedEmbeddingGateway::default()),
        t.clock.clone(),
        Arc::new(FixedJitter::default()),
        reqwest::Client::new(),
    )
    .expect("reopen persistence service after mid-index restart");
    let resumed = reopened
        .step_history_fts_background(1, 5)
        .expect("resume batch after restart");
    assert!(
        !resumed.rebuilt_from_scratch,
        "G11: restart MUST resume from persisted cursor"
    );
    assert_eq!(resumed.indexed_events, 5);
    assert!(resumed.cursor_event_id > cursor_after_first);

    // Finish remaining 2 events -> total indexed across all rows, zero duplicates.
    let tail = reopened
        .step_history_fts_background(2, 5)
        .expect("finish tail");
    assert_eq!(tail.indexed_events, 2);
    let final_hit = reopened
        .search_history_fts(&ikore_core::host::history_fts::HistorySearchOptions::new(
            &t.project_id,
            "g11_cursor_batch_token_12",
        ))
        .expect("final hit after cursor resume");
    assert_eq!(
        final_hit.status,
        ikore_core::host::history_fts::HistorySearchStatus::Ready
    );
    assert_eq!(final_hit.hits.len(), 1);
}
