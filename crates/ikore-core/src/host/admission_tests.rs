//! Unit and service-level tests for Sublayer 2A unified admission, limits, resource sampling,
//! and safe Job-Object termination (`N34`, `N45`, `N78`, `N119`, `N120`, `N150`, `N153`, `I38`–`I40`).

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};

use chrono::{DateTime, Duration as ChronoDuration, TimeZone, Utc};
use ikore_contracts::custom_pipeline::{StepAgent, StepTransport};
use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{
    AgentBlockV1, AgentPermissionsV1, PipelineFileV1, PipelineInputPort, PortTrigger,
    RetriggerPolicy,
};
use ikore_terminal::{
    JobDetailedSample, JobLightSample, MemoryMetric, NativeResourceProbe, OsProcessIdentity,
    ProcessIdentity, ProcessTreeJob, RawProcessEntry, SystemMemory,
};
use rusqlite::params;

use crate::host::admission::{
    AdmissionDecision, AdmissionPriority, AdmissionWarning, CliMemoryWeights, WaitReason,
};
use crate::host::policy::{JobOrigin, is_background_work, resolve_agent_runtime_policy};
use crate::host::resources::{
    ResourceBand, SubsystemKind, SubsystemRestartOutcome, TerminationOutcome, TerminationRefusal,
    TrackedJobRegistration,
};
use crate::host::{Limits, disk::GB};
use crate::llm::{Clock, JitterSource};
use crate::persistence_service::{
    CreateProjectRequest, CreatePulsationRequest, PersistenceService, PulsationStage,
};

struct ManualTestClock {
    now: Mutex<DateTime<Utc>>,
}

impl ManualTestClock {
    fn new(secs: i64) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(Utc.timestamp_opt(secs, 0).single().unwrap()),
        })
    }

    fn advance_ms(&self, ms: i64) {
        let mut guard = self.now.lock().unwrap();
        *guard += ChronoDuration::milliseconds(ms);
    }
}

impl Clock for ManualTestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.now.lock().unwrap()
    }
}

struct ZeroJitter;
impl JitterSource for ZeroJitter {
    fn factor(&self, _key: &str, _attempt: u32) -> f64 {
        0.0
    }
}

struct NullLlmSink;
impl crate::llm::LlmEventSink for NullLlmSink {
    fn emit(&self, _envelope: &crate::llm::LlmEventEnvelope) {}
}

struct NullEmbedding;
impl crate::embedding_service::EmbeddingGateway for NullEmbedding {
    fn embed<'a>(
        &'a self,
        _model: &'a str,
        _prompt: &'a str,
    ) -> crate::embedding_service::EmbeddingFuture<'a> {
        Box::pin(async { Ok(vec![0.0; 4]) })
    }
}

struct NullCreds;
impl crate::llm::CredentialStore for NullCreds {
    fn get(&self, _credential_ref: &str) -> Result<Option<String>, crate::llm::LlmError> {
        Ok(None)
    }
    fn set(&self, _credential_ref: &str, _secret: &str) -> Result<(), crate::llm::LlmError> {
        Ok(())
    }
    fn delete(&self, _credential_ref: &str) -> Result<bool, crate::llm::LlmError> {
        Ok(false)
    }
}

fn service_with_clock(root: &std::path::Path, clock: Arc<ManualTestClock>) -> PersistenceService {
    PersistenceService::initialize_with_dependencies(
        root,
        Arc::new(NullLlmSink),
        Arc::new(NullCreds),
        Arc::new(NullEmbedding),
        clock,
        Arc::new(ZeroJitter),
        reqwest::Client::new(),
    )
    .unwrap()
}

struct FakeProbe {
    cores: u32,
    memory: Mutex<SystemMemory>,
    light_calls: AtomicUsize,
    detailed_calls: AtomicUsize,
    table_calls: AtomicUsize,
    detailed_barrier: Mutex<Option<Arc<Barrier>>>,
    identities: Mutex<HashMap<u32, OsProcessIdentity>>,
    table: Mutex<Vec<RawProcessEntry>>,
}

impl FakeProbe {
    fn new(total_gib: u64, avail_gib: u64) -> Arc<Self> {
        let gib = 1024 * 1024 * 1024;
        Arc::new(Self {
            cores: 8,
            memory: Mutex::new(SystemMemory {
                total_bytes: total_gib * gib,
                available_bytes: avail_gib * gib,
            }),
            light_calls: AtomicUsize::new(0),
            detailed_calls: AtomicUsize::new(0),
            table_calls: AtomicUsize::new(0),
            detailed_barrier: Mutex::new(None),
            identities: Mutex::new(HashMap::new()),
            table: Mutex::new(Vec::new()),
        })
    }

    fn set_memory(&self, total_bytes: u64, available_bytes: u64) {
        *self.memory.lock().unwrap() = SystemMemory {
            total_bytes,
            available_bytes,
        };
    }
}

impl NativeResourceProbe for FakeProbe {
    fn logical_cores(&self) -> u32 {
        self.cores
    }

    fn system_memory(&self) -> io::Result<SystemMemory> {
        Ok(*self.memory.lock().unwrap())
    }

    fn sample_job_light(&self, job: &ProcessTreeJob) -> io::Result<JobLightSample> {
        self.light_calls.fetch_add(1, Ordering::AcqRel);
        Ok(JobLightSample {
            active_processes: 1,
            total_processes: 1,
            total_cpu_100ns: 10_000_000,
            working_set_bytes: 128 * 1024 * 1024,
            private_bytes: 96 * 1024 * 1024,
            pid_count: if job.root_pid() > 0 { 1 } else { 0 },
        })
    }

    fn sample_job_detailed(&self, job: &ProcessTreeJob) -> io::Result<JobDetailedSample> {
        self.detailed_calls.fetch_add(1, Ordering::AcqRel);
        if let Some(barrier) = self.detailed_barrier.lock().unwrap().clone() {
            barrier.wait();
        }
        let pid = job.root_pid();
        Ok(JobDetailedSample {
            light: JobLightSample {
                active_processes: 1,
                total_processes: 1,
                total_cpu_100ns: 10_000_000,
                working_set_bytes: 128 * 1024 * 1024,
                private_bytes: 96 * 1024 * 1024,
                pid_count: 1,
            },
            processes: vec![RawProcessEntry {
                pid,
                parent_pid: 0,
                exe_name: "fake-cli.exe".to_owned(),
                creation_time_100ns: job.root_creation_time_100ns(),
                cpu_time_100ns: 10_000_000,
                working_set_bytes: 128 * 1024 * 1024,
                private_bytes: 96 * 1024 * 1024,
            }],
        })
    }

    fn sample_process_table(&self) -> io::Result<Vec<RawProcessEntry>> {
        self.table_calls.fetch_add(1, Ordering::AcqRel);
        if let Some(barrier) = self.detailed_barrier.lock().unwrap().clone() {
            barrier.wait();
        }
        Ok(self.table.lock().unwrap().clone())
    }

    fn read_process_identity(&self, pid: u32) -> io::Result<Option<OsProcessIdentity>> {
        Ok(self.identities.lock().unwrap().get(&pid).copied())
    }
}

fn create_project_and_pulsation(
    service: &PersistenceService,
    root: &std::path::Path,
    name: &str,
    stage: PulsationStage,
    origin: JobOrigin,
) -> (String, String) {
    let ws = root.join(name);
    std::fs::create_dir_all(&ws).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: ws.to_string_lossy().into_owned(),
            name: Some(name.to_owned()),
        })
        .unwrap()
        .project;
    let pulse = service
        .create_pulsation(CreatePulsationRequest {
            project_id: project.id.clone(),
            feature_name: format!("Feature {name}"),
        })
        .unwrap()
        .pulsation;
    static NEXT_SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = NEXT_SEQ.fetch_add(1, Ordering::Relaxed);
    let created_at = Utc
        .timestamp_opt(1_765_756_800 + seq as i64, 0)
        .single()
        .unwrap()
        .to_rfc3339();
    let db = service.connection().unwrap();
    db.execute(
        "UPDATE pulsations SET stage=?2, created_at=?3 WHERE id=?1",
        params![pulse.id, stage.as_db_value(), created_at],
    )
    .unwrap();
    db.execute(
        "UPDATE jobs SET kind=?2, origin=?3 WHERE pulsation_id=?1",
        params![
            pulse.id,
            format!("run_stage::{}", stage.as_db_value()),
            origin.as_db_value()
        ],
    )
    .unwrap();
    (project.id, pulse.id)
}

#[test]
fn multi_project_claims_admit_in_parallel_up_to_global_cap() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_765_800_000);
    let service = service_with_clock(dir.path(), clock);
    service.host().resources().set_probe(FakeProbe::new(32, 20));
    service
        .update_host_limits(Limits {
            max_concurrent_clis: 3,
            ..Limits::default()
        })
        .unwrap();

    let mut pulses = Vec::new();
    for idx in 0..4 {
        let (_, pulse) = create_project_and_pulsation(
            &service,
            dir.path(),
            &format!("proj_{idx}"),
            PulsationStage::Specification,
            JobOrigin::Developer,
        );
        pulses.push(pulse);
    }

    // First 3 distinct projects admit concurrently (single-slot bottleneck is gone).
    let mut claimed = Vec::new();
    for _ in 0..3 {
        let (job, _) = service
            .claim_next_pending_job()
            .unwrap()
            .expect("should admit up to global cap 3");
        claimed.push(job);
    }
    assert_eq!(claimed.len(), 3);

    // 4th project hits the editable global cap and records a visible WaitReason.
    assert!(service.claim_next_pending_job().unwrap().is_none());
    let claimed_pulses: std::collections::HashSet<&str> = claimed
        .iter()
        .filter_map(|job| job.pulsation_id.as_deref())
        .collect();
    let waiting_pulse = pulses
        .iter()
        .find(|pulse| !claimed_pulses.contains(pulse.as_str()))
        .expect("one of the 4 pulsations must remain unclaimed")
        .clone();
    let wait = service
        .admission_wait_reason(&waiting_pulse)
        .expect("4th pulsation must expose visible wait reason");
    assert_eq!(wait, WaitReason::GlobalCliCap { active: 3, cap: 3 });

    // Releasing one slot allows the 4th project to be claimed immediately.
    service
        .release_runtime_slot(&format!("{}:{}", claimed[0].id, claimed[0].attempts))
        .unwrap();
    let (fourth, _) = service
        .claim_next_pending_job()
        .unwrap()
        .expect("4th pulsation should claim after slot release");
    assert_eq!(fourth.pulsation_id.as_deref(), Some(waiting_pulse.as_str()));
    assert!(service.admission_wait_reason(&waiting_pulse).is_none());
}

#[test]
fn project_cli_cap_limits_one_project_without_starving_others() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_765_800_000);
    let service = service_with_clock(dir.path(), clock);
    service.host().resources().set_probe(FakeProbe::new(32, 20));

    let (proj_a, pulse_a) = create_project_and_pulsation(
        &service,
        dir.path(),
        "proj_a",
        PulsationStage::Specification,
        JobOrigin::Developer,
    );
    let (proj_b, pulse_b) = create_project_and_pulsation(
        &service,
        dir.path(),
        "proj_b",
        PulsationStage::Specification,
        JobOrigin::Developer,
    );

    // Cap project A at 1 CLI and occupy its 1 slot via a background/manual slot.
    service.set_project_cli_limit(&proj_a, Some(1)).unwrap();
    assert_eq!(service.project_cli_limit(&proj_a).unwrap(), Some(1));
    let _manual_a = service
        .admit_manual_execution(&proj_a, "manual-a-1", None)
        .unwrap();

    // Project A is capped (1/1), so Project B MUST be admitted without starvation!
    let (claimed, _) = service
        .claim_next_pending_job()
        .unwrap()
        .expect("Project B must not be starved by Project A cap");
    assert_eq!(claimed.pulsation_id.as_deref(), Some(pulse_b.as_str()));
    assert_eq!(
        service.admission_wait_reason(&pulse_a),
        Some(WaitReason::ProjectCliCap {
            project_id: proj_a.clone(),
            active: 1,
            cap: 1,
        })
    );
    assert!(service.admission_wait_reason(&pulse_b).is_none());
    let _ = proj_b;
}

#[test]
fn priority_order_viewing_over_developer_over_background_and_always_foreground() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_765_800_000);
    let service = service_with_clock(dir.path(), clock);
    service.host().resources().set_probe(FakeProbe::new(32, 20));

    // Create in reverse priority order: background first, developer second, viewing third.
    let (_, bg_pulse) = create_project_and_pulsation(
        &service,
        dir.path(),
        "p_bg",
        PulsationStage::Specification,
        JobOrigin::Background,
    );
    let (_, dev_pulse) = create_project_and_pulsation(
        &service,
        dir.path(),
        "p_dev",
        PulsationStage::Specification,
        JobOrigin::Developer,
    );
    let (_, viewed_pulse) = create_project_and_pulsation(
        &service,
        dir.path(),
        "p_viewed",
        PulsationStage::Specification,
        JobOrigin::Background,
    );

    // Developer is currently viewing `viewed_pulse` -> promotes it above developer & background.
    service.set_viewing_execution(Some(viewed_pulse.clone()));

    let (first, _) = service.claim_next_pending_job().unwrap().unwrap();
    let (second, _) = service.claim_next_pending_job().unwrap().unwrap();
    let (third, _) = service.claim_next_pending_job().unwrap().unwrap();
    assert_eq!(first.pulsation_id.as_deref(), Some(viewed_pulse.as_str()));
    assert_eq!(second.pulsation_id.as_deref(), Some(dev_pulse.as_str()));
    assert_eq!(third.pulsation_id.as_deref(), Some(bg_pulse.as_str()));

    // Verify `alwaysForeground` contract field promotes background pipelines in AgentRuntimePolicy.
    let agent_id = AgentId::try_new("a1").unwrap();
    let mut pipeline_file = PipelineFileV1 {
        schema_version: 1,
        name: "Foreground Pipe".to_owned(),
        description: None,
        retrigger: RetriggerPolicy::Queue,
        always_foreground: true,
        may_exceed_quota: false,
        silent: false,
        max_tokens_per_execution: None,
        artifact_types: Vec::new(),
        agents: vec![AgentBlockV1 {
            id: agent_id.clone(),
            display_name: Some("Alpha".to_owned()),
            instructions: "Run.".to_owned(),
            agent: StepAgent {
                transport: StepTransport::Cli,
                backend: Some("claude".to_owned()),
                model: None,
                model_profile: None,
                thinking_level: "default".to_owned(),
                api_route_id: None,
            },
            permissions: AgentPermissionsV1::default(),
            limits: Default::default(),
            loop_config: None,
            fallback: Default::default(),
            produces_summary: false,
            allow_cli_subagents: false,
            checkpoint: None,
            calls: Vec::new(),
        }],
        links: Vec::new(),
        input: PipelineInputPort {
            delivery: vec![agent_id],
            hidden_from: Vec::new(),
            trigger: PortTrigger::Manual,
            inputs: Vec::new(),
        },
        output: None,
        actions: Vec::new(),
        max_hops: None,
    };
    let fg_policy = resolve_agent_runtime_policy(Some(&pipeline_file), "a1");
    assert!(fg_policy.always_foreground);
    assert!(!is_background_work(
        JobOrigin::Background,
        &fg_policy,
        false
    ));
    assert_eq!(
        AdmissionPriority::classify(JobOrigin::Background, &fg_policy, false),
        AdmissionPriority::Developer
    );

    pipeline_file.always_foreground = false;
    let bg_policy = resolve_agent_runtime_policy(Some(&pipeline_file), "a1");
    assert!(is_background_work(JobOrigin::Background, &bg_policy, false));
    assert_eq!(
        AdmissionPriority::classify(JobOrigin::Background, &bg_policy, false),
        AdmissionPriority::Background
    );
}

#[test]
fn ram_reserve_blocks_above_threshold_and_cpu_knee_warns_without_blocking() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_765_800_000);
    let service = service_with_clock(dir.path(), Arc::clone(&clock));
    let gib = 1024 * 1024 * 1024u64;
    let mib = 1024 * 1024u64;

    // 10 GiB total RAM -> 10% reserve = 1024 MiB.
    // With 1200 MiB free and a 384 MiB CLI weight -> projected free = 816 MiB < 1024 MiB -> Wait!
    let probe = FakeProbe::new(10, 1);
    probe.set_memory(10 * gib, 1200 * mib);
    service
        .host()
        .resources()
        .set_probe(Arc::clone(&probe) as Arc<dyn NativeResourceProbe>);
    service.set_cli_memory_weights(CliMemoryWeights {
        default_bytes: 384 * mib,
        ..CliMemoryWeights::default()
    });

    let decision = service
        .evaluate_execution_admission("proj-1", "exec-low-ram", AdmissionPriority::Developer, None)
        .unwrap();
    assert!(matches!(
        decision,
        AdmissionDecision::Wait {
            reason: WaitReason::InsufficientFreeRam { .. }
        }
    ));
    assert!(service.admission_wait_reason("exec-low-ram").is_some());

    // Now provide ample RAM (4 GiB free) and simulate 7 active CPU-heavy units (so adding 1 hits
    // the measured M2 knee = 8): admission MUST SUCCEED with a non-blocking CpuForegroundKnee warning!
    clock.advance_ms(2_000);
    probe.set_memory(10 * gib, 4 * gib);
    service.set_active_cpu_units_override(Some(7));

    let decision = service
        .evaluate_execution_admission("proj-1", "exec-knee", AdmissionPriority::Developer, None)
        .unwrap();
    match decision {
        AdmissionDecision::Admit { warnings } => {
            assert_eq!(warnings.len(), 1);
            assert!(matches!(
                warnings[0],
                AdmissionWarning::CpuForegroundKnee {
                    active_cpu_units: 8,
                    knee: 8
                }
            ));
        }
        other => panic!("expected Admit with CPU knee warning, got {other:?}"),
    }
    // Deduplication (Lesson 8): a second admission at 8+ CPU units keeps ONE warning per cause.
    let _ = service
        .evaluate_execution_admission("proj-1", "exec-knee-2", AdmissionPriority::Developer, None)
        .unwrap();
    let status = service.admission_status().unwrap();
    assert_eq!(
        status
            .warnings
            .iter()
            .filter(|w| w.cause_key() == "cpu_foreground_knee")
            .count(),
        1
    );
}

#[test]
fn wait_reason_is_visible_and_poisoned_item_does_not_stall_others() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_765_800_000);
    let service = service_with_clock(dir.path(), clock);
    service.host().resources().set_probe(FakeProbe::new(32, 20));

    let (proj_bad, pulse_bad) = create_project_and_pulsation(
        &service,
        dir.path(),
        "proj_bad",
        PulsationStage::Specification,
        JobOrigin::Developer,
    );
    let (_, pulse_good) = create_project_and_pulsation(
        &service,
        dir.path(),
        "proj_good",
        PulsationStage::Specification,
        JobOrigin::Developer,
    );

    // Ensure `pulse_bad` sorts strictly ahead of `pulse_good` regardless of random UUIDs.
    {
        let db = service.connection().unwrap();
        db.execute(
            "UPDATE pulsations SET created_at='2026-12-15T00:00:00Z' WHERE id=?1",
            [&pulse_bad],
        )
        .unwrap();
        db.execute(
            "UPDATE pulsations SET created_at='2026-12-15T00:00:01Z' WHERE id=?1",
            [&pulse_good],
        )
        .unwrap();
    }

    // Poison `proj_bad` via a branch switch (and also test an invalid origin via disabled check):
    // First test branch switch wait visibility + non-starvation of `pulse_good`.
    let sky = crate::sky_host::app::sky_app(service.database_path());
    let _switch_guard = sky.enter_branch_switch_guard(&proj_bad);

    let (claimed, _) = service
        .claim_next_pending_job()
        .unwrap()
        .expect("healthy project must advance even while first candidate is blocked");
    assert_eq!(claimed.pulsation_id.as_deref(), Some(pulse_good.as_str()));
    assert_eq!(
        service.admission_wait_reason(&pulse_bad),
        Some(WaitReason::BranchSwitch {
            project_id: proj_bad.clone(),
        })
    );
    drop(_switch_guard);

    // Lesson 8: cancelling `pulse_bad` clears its wait reason so no ghost alert remains.
    service
        .cancel_pulsation_jobs(crate::persistence_service::CancelPulsationJobsRequest {
            pulsation_id: pulse_bad.clone(),
        })
        .unwrap();
    assert!(
        service.admission_wait_reason(&pulse_bad).is_none(),
        "cancelling an execution must clear its wait reason (no ghost alerts)"
    );
}

#[test]
fn manual_execution_counts_toward_capacity_and_never_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_765_800_000);
    let service = service_with_clock(dir.path(), clock);
    service.host().resources().set_probe(FakeProbe::new(32, 20));
    service
        .update_host_limits(Limits {
            max_concurrent_clis: 1,
            ..Limits::default()
        })
        .unwrap();

    let (proj_a, pulse_a) = create_project_and_pulsation(
        &service,
        dir.path(),
        "proj_a",
        PulsationStage::Specification,
        JobOrigin::Developer,
    );

    // Start 2 manual executions even though global cap is 1: manual NEVER blocks, only warns!
    let guard_1 = service
        .admit_manual_execution(&proj_a, "manual-1", None)
        .unwrap();
    assert!(guard_1.warnings().is_empty());

    let guard_2 = service
        .admit_manual_execution(&proj_a, "manual-2", None)
        .unwrap();
    assert!(
        guard_2.warnings().iter().any(|w| matches!(
            w,
            AdmissionWarning::ManualExceedsGlobalCap { active: 2, cap: 1 }
        )),
        "second manual run above cap must emit advisory warning without blocking"
    );

    // Meanwhile, automatic pulsation sees capacity 2/1 used and waits with visible reason.
    assert!(service.claim_next_pending_job().unwrap().is_none());
    assert_eq!(
        service.admission_wait_reason(&pulse_a),
        Some(WaitReason::GlobalCliCap { active: 2, cap: 1 })
    );

    // Dropping both manual guards frees capacity and allows automatic claim.
    drop(guard_2);
    drop(guard_1);
    let (claimed, _) = service
        .claim_next_pending_job()
        .unwrap()
        .expect("automatic work resumes after manual runs finish");
    assert_eq!(claimed.pulsation_id.as_deref(), Some(pulse_a.as_str()));
}

#[test]
fn limits_legacy_json_defaults_and_rejects_invalid_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_765_800_000);
    let service = service_with_clock(dir.path(), Arc::clone(&clock));

    // Legacy JSON containing ONLY 1A fields deserializes cleanly with all 2A baseline defaults.
    {
        let db = service.connection().unwrap();
        db.execute(
            "INSERT OR REPLACE INTO runtime_settings(key,value,updated_at) VALUES('host.limits.v1',?1,'2026-12-15T00:00:00Z')",
            [r#"{"prevent_idle_sleep":false,"yellow_percent":20,"red_percent":8,"yellow_bytes":60000000000,"red_bytes":10000000000,"cache_bytes":15000000000}"#],
        )
        .unwrap();
    }
    drop(service);
    let reloaded = service_with_clock(dir.path(), clock);
    let loaded = reloaded.host().limits();
    assert!(!loaded.prevent_idle_sleep);
    assert_eq!(loaded.yellow_percent, 20);
    assert_eq!(loaded.max_concurrent_clis, 30);
    assert_eq!(loaded.cpu_warning_active_units, 8);
    assert_eq!(loaded.ram_reserve_percent, 10);
    assert_eq!(loaded.ram_amber_percent, 25);
    assert_eq!(loaded.load_amber_percent, 60);
    assert_eq!(loaded.load_red_percent, 90);
    assert_eq!(loaded.light_sample_interval_ms, 1_000);
    assert_eq!(loaded.detailed_sample_interval_ms, 500);
    assert_eq!(loaded.background_cpu_cap_percent, 50);
    assert!(loaded.background_eco_qos);

    // Invalid ranges are rejected cleanly without mutating stored limits (Lesson 10).
    let invalid_cases = [
        Limits {
            max_concurrent_clis: 0,
            ..Limits::default()
        },
        Limits {
            max_concurrent_clis: 500,
            ..Limits::default()
        },
        Limits {
            ram_reserve_percent: 0,
            ..Limits::default()
        },
        Limits {
            ram_reserve_percent: 30,
            ram_amber_percent: 20,
            ..Limits::default()
        },
        Limits {
            load_amber_percent: 95,
            load_red_percent: 90,
            ..Limits::default()
        },
        Limits {
            light_sample_interval_ms: 100,
            ..Limits::default()
        },
        Limits {
            detailed_sample_interval_ms: 100,
            ..Limits::default()
        },
        Limits {
            background_cpu_cap_percent: 0,
            ..Limits::default()
        },
        Limits {
            background_cpu_cap_percent: 101,
            ..Limits::default()
        },
        Limits {
            cache_bytes: 0,
            ..Limits::default()
        },
        Limits {
            red_bytes: 60 * GB,
            yellow_bytes: 50 * GB,
            ..Limits::default()
        },
    ];
    for bad in invalid_cases {
        assert!(
            reloaded.update_host_limits(bad).is_err(),
            "expected invalid limits to be rejected: {bad:?}"
        );
    }
    assert_eq!(reloaded.host().limits(), loaded);
}

#[test]
fn detailed_sampling_requires_subscriber_coalesces_readers_and_keeps_per_owner_memory() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_765_800_000);
    let service = service_with_clock(dir.path(), Arc::clone(&clock));
    let probe = FakeProbe::new(32, 16);
    *probe.table.lock().unwrap() = vec![
        RawProcessEntry {
            pid: std::process::id(),
            parent_pid: 0,
            exe_name: "ikore.exe".to_owned(),
            creation_time_100ns: 1_000,
            cpu_time_100ns: 5_000_000,
            working_set_bytes: 256 * 1024 * 1024,
            private_bytes: 200 * 1024 * 1024,
        },
        RawProcessEntry {
            pid: 99_001,
            parent_pid: 1,
            exe_name: "ollama.exe".to_owned(),
            creation_time_100ns: 500,
            cpu_time_100ns: 1_000_000,
            working_set_bytes: 512 * 1024 * 1024,
            private_bytes: 480 * 1024 * 1024,
        },
    ];
    service
        .host()
        .resources()
        .set_probe(Arc::clone(&probe) as Arc<dyn NativeResourceProbe>);

    // 1. Zero subscribers -> ZERO detailed probe calls (I39).
    assert!(service.sample_resources_detailed().is_none());
    assert_eq!(probe.detailed_calls.load(Ordering::Acquire), 0);
    assert_eq!(probe.table_calls.load(Ordering::Acquire), 0);

    // 2. Open RAII ResourceView -> 3 concurrent/interval readers share ONE sample!
    let view = service.open_resource_view();
    let barrier = Arc::new(Barrier::new(3));
    let snaps: Vec<_> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..3 {
            let s = service.clone();
            let b = Arc::clone(&barrier);
            handles.push(scope.spawn(move || {
                b.wait();
                s.sample_resources_detailed()
                    .expect("detailed sample with active ResourceView")
            }));
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(
        probe.table_calls.load(Ordering::Acquire),
        1,
        "three concurrent readers must share one single-flight/cached detailed sample"
    );
    assert!(Arc::ptr_eq(&snaps[0], &snaps[1]));
    assert!(Arc::ptr_eq(&snaps[1], &snaps[2]));

    // Header explicitly declares memory metric; memory is per-owner (App & Ollama separate, no grand total).
    assert_eq!(snaps[0].light.memory_metric, MemoryMetric::WorkingSet);
    assert_eq!(snaps[0].light.memory_metric_header, "Working set");
    assert_eq!(snaps[0].external_owners.len(), 2);
    assert_eq!(snaps[0].external_owners[0].label, "Ikore");
    assert_eq!(snaps[0].external_owners[1].label, "Ollama");

    // Baseline color bands check (M2/M3: RAM red < 10%, amber < 25%, load amber >= 60%, red >= 90%).
    let limits = Limits::default();
    assert_eq!(
        ResourceBand::for_free_ram(
            SystemMemory {
                total_bytes: 100,
                available_bytes: 9
            },
            limits
        ),
        ResourceBand::Red
    );
    assert_eq!(
        ResourceBand::for_free_ram(
            SystemMemory {
                total_bytes: 100,
                available_bytes: 24
            },
            limits
        ),
        ResourceBand::Amber
    );
    assert_eq!(
        ResourceBand::for_free_ram(
            SystemMemory {
                total_bytes: 100,
                available_bytes: 50
            },
            limits
        ),
        ResourceBand::Green
    );
    assert_eq!(ResourceBand::for_load(17, 30, limits), ResourceBand::Green);
    assert_eq!(ResourceBand::for_load(18, 30, limits), ResourceBand::Amber);
    assert_eq!(ResourceBand::for_load(27, 30, limits), ResourceBand::Red);

    // Advancing clock past 500 ms triggers a second sample; dropping `ResourceView` stops sampling.
    clock.advance_ms(600);
    let _ = service.sample_resources_detailed().unwrap();
    assert_eq!(probe.table_calls.load(Ordering::Acquire), 2);
    drop(view);
    clock.advance_ms(600);
    assert!(service.sample_resources_detailed().is_none());
    assert_eq!(probe.table_calls.load(Ordering::Acquire), 2);
}

#[test]
fn reused_pid_refused_exited_root_safe_bulk_two_phase_and_subsystem_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_765_800_000);
    let service = service_with_clock(dir.path(), clock);
    let probe = FakeProbe::new(32, 20);
    service
        .host()
        .resources()
        .set_probe(Arc::clone(&probe) as Arc<dyn NativeResourceProbe>);

    let (proj_id, pulse_a) = create_project_and_pulsation(
        &service,
        dir.path(),
        "proj_term",
        PulsationStage::Code,
        JobOrigin::Developer,
    );
    // Write a project file to confirm N45: cancellation preserves workspace files!
    let kept_file = dir.path().join("proj_term").join("keep.txt");
    std::fs::write(&kept_file, "preserve me").unwrap();

    // Spawn two real harmless short/wait child processes via ProcessTreeJob to exercise real Job termination.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let spawn_sleeper = || {
        rt.block_on(async {
            #[cfg(windows)]
            let mut cmd = {
                let mut c = tokio::process::Command::new("cmd.exe");
                c.args(["/C", "ping -n 30 127.0.0.1 >NUL"]);
                c
            };
            #[cfg(not(windows))]
            let mut cmd = {
                let mut c = tokio::process::Command::new("sleep");
                c.arg("30");
                c
            };
            ProcessTreeJob::spawn(&mut cmd).expect("spawn test child")
        })
    };

    let (mut child_reused, job_reused) = spawn_sleeper();
    let job_reused = Arc::new(job_reused);
    let reused_pid = job_reused.root_pid();
    let original_creation = job_reused.root_creation_time_100ns().max(10_000);
    let stale_target = ProcessIdentity {
        pid: reused_pid,
        creation_time_100ns: original_creation,
        execution_id: "exec-reused".to_owned(),
        agent_id: Some("code".to_owned()),
    };
    service.register_tracked_job(TrackedJobRegistration {
        owner_id: "owner-reused".to_owned(),
        label: "Code (reused)".to_owned(),
        project_id: proj_id.clone(),
        execution_id: "exec-reused".to_owned(),
        agent_id: Some("code".to_owned()),
        identity: stale_target.clone(),
        job: Arc::clone(&job_reused),
        background: false,
    });
    // Simulate OS PID reuse between snapshot and click: same PID, DIFFERENT creation_time!
    probe.identities.lock().unwrap().insert(
        reused_pid,
        OsProcessIdentity {
            pid: reused_pid,
            creation_time_100ns: original_creation + 999_999,
            alive: true,
        },
    );

    let reused_outcome = service.terminate_execution_process(&stale_target).unwrap();
    assert_eq!(
        reused_outcome,
        TerminationOutcome::Refused {
            reason: TerminationRefusal::IdentityChanged,
            message: "Refresh before trying again".to_owned(),
        }
    );
    // Crucial I40 proof: the live child whose PID was "reused" was NOT terminated!
    assert!(
        child_reused.try_wait().unwrap().is_none(),
        "reused PID process MUST NOT be terminated"
    );

    // Exited / missing root is refused cleanly without panic (I40).
    let exited_target = ProcessIdentity {
        pid: 999_999,
        creation_time_100ns: 12_345,
        execution_id: "exec-already-gone".to_owned(),
        agent_id: None,
    };
    assert_eq!(
        service.terminate_execution_process(&exited_target).unwrap(),
        TerminationOutcome::Refused {
            reason: TerminationRefusal::AlreadyExited,
            message: "Process has already exited.".to_owned(),
        }
    );

    // Valid target + stale target in a 2-phase bulk plan (I40, N120, Lesson 1).
    let (mut child_valid, job_valid) = spawn_sleeper();
    let job_valid = Arc::new(job_valid);
    let valid_pid = job_valid.root_pid();
    let valid_creation = job_valid.root_creation_time_100ns().max(20_000);
    let valid_target = ProcessIdentity {
        pid: valid_pid,
        creation_time_100ns: valid_creation,
        execution_id: pulse_a.clone(),
        agent_id: Some("code".to_owned()),
    };
    service.register_tracked_job(TrackedJobRegistration {
        owner_id: "owner-valid".to_owned(),
        label: "Code (valid)".to_owned(),
        project_id: proj_id,
        execution_id: pulse_a.clone(),
        agent_id: Some("code".to_owned()),
        identity: valid_target.clone(),
        job: Arc::clone(&job_valid),
        background: false,
    });
    probe.identities.lock().unwrap().insert(
        valid_pid,
        OsProcessIdentity {
            pid: valid_pid,
            creation_time_100ns: valid_creation,
            alive: true,
        },
    );

    // Phase 1: plan lists all affected executions WITHOUT killing anything.
    let plan = service.plan_bulk_termination(&[stale_target.clone(), valid_target.clone()]);
    assert_eq!(plan.entries.len(), 2);
    assert!(!plan.entries[0].still_valid);
    assert_eq!(
        plan.entries[0].refusal_preview.as_deref(),
        Some("Refresh before trying again")
    );
    assert!(plan.entries[1].still_valid);
    assert!(child_valid.try_wait().unwrap().is_none());

    // Phase 2: confirm refuses stale target and cancels valid target via Job Object + N45!
    let report = service.confirm_bulk_termination(&plan).unwrap();
    assert_eq!(report.outcomes.len(), 2);
    assert!(matches!(
        report.outcomes[0].1,
        TerminationOutcome::Refused {
            reason: TerminationRefusal::IdentityChanged,
            ..
        }
    ));
    assert_eq!(
        report.outcomes[1].1,
        TerminationOutcome::Cancelled {
            execution_id: pulse_a.clone()
        }
    );
    // Clean up both test children cleanly.
    rt.block_on(async {
        #[cfg(not(windows))]
        let _ = child_valid.kill().await;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), child_valid.wait()).await;
        job_reused.terminate();
        let _ = child_reused.kill().await;
        let _ = child_reused.wait().await;
    });
    // N45: workspace file was preserved after cancellation!
    assert_eq!(std::fs::read_to_string(&kept_file).unwrap(), "preserve me");

    // Subsystem restart actions: Sky & MCP bridge owned by Ikore; Ollama is external (F28-Q28).
    let sky_restart = service.restart_subsystem(SubsystemKind::Sky).unwrap();
    assert!(matches!(
        sky_restart,
        SubsystemRestartOutcome::Restarted {
            subsystem: SubsystemKind::Sky,
            ..
        }
    ));
    let _enter = rt.enter();
    let mcp_restart = service.restart_subsystem(SubsystemKind::McpBridge).unwrap();
    #[cfg(windows)]
    assert!(matches!(
        mcp_restart,
        SubsystemRestartOutcome::Restarted {
            subsystem: SubsystemKind::McpBridge,
            ..
        }
    ));
    #[cfg(not(windows))]
    assert!(matches!(
        mcp_restart,
        SubsystemRestartOutcome::Unsupported {
            subsystem: SubsystemKind::McpBridge,
            ..
        }
    ));
    let ollama_restart = service.restart_subsystem(SubsystemKind::Ollama).unwrap();
    assert!(matches!(
        ollama_restart,
        SubsystemRestartOutcome::Unsupported {
            subsystem: SubsystemKind::Ollama,
            ..
        }
    ));
}
