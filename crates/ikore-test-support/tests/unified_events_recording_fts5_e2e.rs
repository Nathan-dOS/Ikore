//! Feature 28 Sublayer 2D integration, boundary, and smoke tests (`I5`, `I43`, `I44`, `I50`,
//! `N95`, `N123`, `N124`, `N131`, `N133`, `N138`, `N207`).
//!
//! Zero network, zero keyring, zero real providers, zero wall-clock sync sleeps.
//! Every test opens a fresh DB copied from the migrated template via `ikore-test-support`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use chrono::Duration as ChronoDuration;
use ikore_contracts::AgentRole;
use ikore_contracts::identity::{AgentId, AgentLabel};
use ikore_contracts::pipeline_file::{AgentFallbackConfigV1, AgentFallbackReserveV1};
use ikore_core::host::admission::AdmissionPriority;
use ikore_core::host::agent_names::{
    CollisionSeverity, DeterministicNameRng, format_agent_display_label, generate_agent_name,
};
use ikore_core::host::execution_summary::DeterministicExecutionState;
use ikore_core::host::fallback::{FallbackEvaluation, FallbackRequest, FallbackTrigger};
use ikore_core::host::history_fts::{
    DEFAULT_FTS_INDEX_BATCH_SIZE, HistorySearchOptions, HistorySearchStatus,
};
use ikore_core::host::timeline::{
    DEFAULT_TIMELINE_BATCH_SIZE, TimelineEventInput, TimelineEventKind, TimelineTokenUsage,
};
use ikore_core::llm::Clock;
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::terminals::{
    AgentExecutionMode, CliBackend, CreateTerminalRunRequest, DOCK_COALESCE_CHUNK_BYTES,
    DOCK_MAX_PENDING_BYTES, DOCK_MAX_SLICES_PER_TICK, DockStream, DockTerminalBuffer,
    ExecutionOrigin, RecordedStream, TerminalError, TerminalEventKind, TerminalRepository,
    TimedRecordingReader, TimedRecordingWriter, recording_dir_for_run,
};
use ikore_test_support::{CoreTestHarness, ManualClock};
use serde_json::json;

struct Harness {
    _inner: CoreTestHarness,
    service: PersistenceService,
    clock: Arc<ManualClock>,
    project_id: String,
}

impl Harness {
    fn new() -> Self {
        let inner = CoreTestHarness::new();
        let service = inner.core().persistence().clone();
        let clock = inner.clock();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: inner.workspace_dir().to_string_lossy().into_owned(),
                name: Some("F28-2D Test Project".into()),
            })
            .expect("create project")
            .project;
        Self {
            _inner: inner,
            service,
            clock,
            project_id: project.id,
        }
    }
}

#[test]
fn i5_dock_buffer_handles_200mb_synthetic_stream_within_2mb_cap_and_exact_omitted_lines() {
    // Stream 200 MiB (204,800 lines of 1,024 bytes each = exactly 209,715,200 bytes) into the
    // bottom-dock buffer and prove memory stays <= 2 MiB, omitted line count is exact, tail is
    // preserved, small chunks < 64 KiB are coalesced, and per-tick work is bounded by slices.
    let mut buffer = DockTerminalBuffer::new();
    let total_lines: u64 = 204_800;
    let payload_pad = "x".repeat(1_024 - 15); // "L00000000:" (10) + pad (1009) + ":END\n" (5) = 1024 bytes

    for idx in 1..=total_lines {
        let line = format!("L{idx:08}:{payload_pad}:END\n");
        buffer.push_chunk(DockStream::Stdout, &line);
    }

    assert!(
        buffer.total_ingested_bytes() >= 200 * 1024 * 1024,
        "test must stream at least 200 MiB (got {})",
        buffer.total_ingested_bytes()
    );
    assert!(
        buffer.pending_bytes() <= DOCK_MAX_PENDING_BYTES,
        "pending_bytes {} exceeded 2 MiB cap {}",
        buffer.pending_bytes(),
        DOCK_MAX_PENDING_BYTES
    );
    assert!(
        buffer.peak_pending_bytes() <= DOCK_MAX_PENDING_BYTES,
        "peak_pending_bytes {} exceeded 2 MiB cap {}",
        buffer.peak_pending_bytes(),
        DOCK_MAX_PENDING_BYTES
    );
    assert!(
        buffer.coalesced_merges() > 0,
        "adjacent chunks smaller than 64 KiB ({DOCK_COALESCE_CHUNK_BYTES} B) must coalesce"
    );

    let tail = buffer.retained_tail_text();
    let kept_lines = tail.lines().count() as u64;
    assert_eq!(
        buffer.omitted_lines() + kept_lines,
        total_lines,
        "omitted_lines ({}) + kept_lines ({kept_lines}) must equal exact total_lines ({total_lines})",
        buffer.omitted_lines()
    );
    let expected_banner = format!("{} lines omitted", buffer.omitted_lines());
    assert_eq!(
        buffer.omitted_banner().as_deref(),
        Some(expected_banner.as_str())
    );
    assert!(
        tail.ends_with(&format!("L{total_lines:08}:{payload_pad}:END\n")),
        "newest tail line must be preserved verbatim"
    );

    // Per-tick UI drain must be strictly bounded by `DOCK_MAX_SLICES_PER_TICK` (counter-based).
    let mut multi_slice_buf = DockTerminalBuffer::with_limits(DOCK_MAX_PENDING_BYTES, 16);
    for i in 0..80 {
        let stream = if i % 2 == 0 {
            DockStream::Stdout
        } else {
            DockStream::Stderr
        };
        multi_slice_buf.push_chunk(stream, &format!("slice-{i:02}\n"));
    }
    let tick1 = multi_slice_buf.drain_tick(DOCK_MAX_SLICES_PER_TICK);
    assert_eq!(tick1.slices_processed, DOCK_MAX_SLICES_PER_TICK);
    assert_eq!(
        tick1.remaining_pending_slices,
        80 - DOCK_MAX_SLICES_PER_TICK
    );
}

#[test]
fn i5_agent_output_limit_is_unchanged_by_dock_2mb_cap() {
    let h = Harness::new();
    let repo = TerminalRepository::new(h.service.database_path());
    repo.ensure_project_configs(&h.project_id, true).unwrap();
    let run = repo
        .create_run(CreateTerminalRunRequest {
            project_id: h.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            origin: ExecutionOrigin::Pipeline,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: Some(CliBackend::Claude),
            model: Some("fixture".into()),
            pulsation_id: None,
            job_id: None,
            agent_run_id: None,
            llm_execution_id: None,
        })
        .unwrap();

    // 3 MiB exceeds the 2 MiB dock cap, yet MUST still be accepted by TerminalRepository
    // because the agent's OutputLimit (32 MiB) did not shrink (`I5`).
    let three_mb = "a".repeat(3 * 1024 * 1024);
    let appended = repo.append_event(
        &run.id,
        1,
        TerminalEventKind::Stdout,
        Some("stdout"),
        &three_mb,
    );
    assert!(
        appended.is_ok(),
        "3 MiB agent event must still pass unchanged 32 MiB OutputLimit: {appended:?}"
    );

    // 33 MiB still triggers TerminalError::OutputLimit (unchanged 32 MiB boundary).
    let thirty_three_mb = "b".repeat(33 * 1024 * 1024);
    let too_large = repo.append_event(
        &run.id,
        2,
        TerminalEventKind::Stdout,
        Some("stdout"),
        &thirty_three_mb,
    );
    assert!(matches!(too_large, Err(TerminalError::OutputLimit)));
}

#[test]
fn n207_timed_recording_writes_seeks_replays_redacts_and_evicts_lru_under_cache_cap() {
    let h = Harness::new();
    let planted_secret = "sk-ant-api03-FAKE99887766554433221100AABBCCDDEEFFGGHHIIJJKKLLMM";

    // Run 1 (oldest recording) — includes planted secret in both prompt and stderr.
    let mut rec1 = h
        .service
        .start_run_recording(&h.project_id, "pipe-main", "run-rec-1", 120, 40)
        .unwrap();
    rec1.write_prompt(&format!("Inspect auth using token {planted_secret}"))
        .unwrap();
    rec1.append_at_ms(100, RecordedStream::Stdout, "step 1: cargo check\n")
        .unwrap();
    let mid = rec1
        .append_at_ms(
            2_500,
            RecordedStream::Stderr,
            &format!("debug header={planted_secret}\n"),
        )
        .unwrap();
    rec1.append_at_ms(6_000, RecordedStream::Stdout, "step 3: ok\n")
        .unwrap();
    let dir1 = rec1.finish().unwrap();

    // Verify zero secret leakage on disk and exact seek/replay fidelity.
    let cast_raw = std::fs::read_to_string(dir1.join("stream.cast")).unwrap();
    let prompt_raw = std::fs::read_to_string(dir1.join("prompt.txt")).unwrap();
    assert!(
        !cast_raw.contains(planted_secret),
        "planted secret leaked into stream.cast"
    );
    assert!(
        !prompt_raw.contains(planted_secret),
        "planted secret leaked into prompt.txt"
    );

    let reader1 = h
        .service
        .open_run_recording_reader("run-rec-1")
        .unwrap()
        .expect("recording reader");
    assert_eq!(reader1.read_header().unwrap().version, 2);
    let all_frames = reader1.read_all_frames().unwrap();
    assert_eq!(all_frames.len(), 3);
    assert_eq!(all_frames[0].text, "step 1: cargo check\n");
    assert_eq!(all_frames[2].text, "step 3: ok\n");

    let (offset, from_2s) = reader1.read_frames_from_ms(2_000).unwrap();
    assert_eq!(offset, Some(mid.byte_offset));
    assert_eq!(from_2s.len(), 2);
    assert_eq!(from_2s[0].elapsed_ms, 2_500);
    assert_eq!(from_2s[1].elapsed_ms, 6_000);

    // Advance clock and create Run 2 (newer) + Run 3 (actively leased during eviction).
    h.clock.advance(ChronoDuration::minutes(5));
    let mut rec2 = h
        .service
        .start_run_recording(&h.project_id, "pipe-main", "run-rec-2", 120, 40)
        .unwrap();
    let big_line = format!("{}\n", "Z".repeat(4_096));
    for i in 0..4 {
        rec2.append_at_ms(i * 500, RecordedStream::Stdout, &big_line)
            .unwrap();
    }
    let dir2 = rec2.finish().unwrap();
    let dir2_size = TimedRecordingReader::open(&dir2).total_bytes().unwrap();

    h.clock.advance(ChronoDuration::minutes(5));
    let mut rec3_active = h
        .service
        .start_run_recording(&h.project_id, "pipe-main", "run-rec-3-active", 120, 40)
        .unwrap();
    rec3_active
        .append_at_ms(100, RecordedStream::Stdout, &big_line)
        .unwrap();
    rec3_active.flush().unwrap();
    let dir3_size = TimedRecordingReader::open(rec3_active.dir())
        .total_bytes()
        .unwrap();
    let dir1_size = TimedRecordingReader::open(&dir1).total_bytes().unwrap();
    assert!(dir1_size > 0 && dir2_size > 0 && dir3_size > 0);

    // Lower the editable cache cap so Run 2 + active Run 3 fit, while Run 1 + Run 2 + Run 3
    // exceeds the cap -> F17 LRU whole-directory eviction removes oldest Run 1 and preserves
    // newer Run 2 and actively leased Run 3.
    let mut limits = h.service.host().limits();
    limits.cache_bytes = dir2_size + dir3_size;
    h.service.update_host_limits(limits).unwrap();
    h.service.enforce_cache_budget().unwrap();

    assert!(
        !dir1.exists(),
        "oldest recording directory must be evicted whole once cache cap is exceeded"
    );
    assert!(
        dir2.exists(),
        "newer recording directory within cap should be preserved"
    );
    assert!(
        rec3_active.dir().exists(),
        "actively leased recording directory must NEVER be evicted"
    );
    let _ = rec3_active.finish().unwrap();
}

#[test]
fn n207_planted_secret_never_appears_in_unified_timeline_or_fts5_index() {
    let h = Harness::new();
    let planted_secret = "ghp_0123456789abcdefghijklmnopqrstuvwxyzABCD";
    let agent_id = AgentId::try_new("agent-redaction-check").unwrap();

    // Write via unified timeline writer directly (prompt + output + identifiers).
    h.service
        .append_timeline_event(&TimelineEventInput {
            execution_id: "exec-secret".into(),
            run_id: "run-secret-1".into(),
            project_id: h.project_id.clone(),
            agent_id: agent_id.clone(),
            agent_label_at_event: Some("Cloud".into()),
            sequence: 1,
            kind: TimelineEventKind::PromptSent,
            occurred_at: h.clock.now().to_rfc3339(),
            tokens: TimelineTokenUsage {
                input_tokens: 120,
                output_tokens: 0,
            },
            summary: format!("Prompt carrying secret {planted_secret}"),
            payload: json!({
                "prompt": format!("export GITHUB_TOKEN={planted_secret}"),
                "content": format!("token is {planted_secret}")
            }),
            identifiers: vec![
                "src/auth/login.rs".into(),
                format!("token:{planted_secret}"),
            ],
        })
        .unwrap();

    // Also write through the CLI TerminalRepository convergence path.
    let repo = TerminalRepository::new(h.service.database_path());
    repo.ensure_project_configs(&h.project_id, true).unwrap();
    let cli_run = repo
        .create_run(CreateTerminalRunRequest {
            project_id: h.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            origin: ExecutionOrigin::Pipeline,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: Some(CliBackend::Claude),
            model: Some("fixture".into()),
            pulsation_id: None,
            job_id: None,
            agent_run_id: None,
            llm_execution_id: None,
        })
        .unwrap();
    repo.append_event(
        &cli_run.id,
        1,
        TerminalEventKind::Message,
        Some("stdout"),
        &format!("Leaked in CLI stream: {planted_secret}"),
    )
    .unwrap();

    // Sync into the separate FTS5 index cache (live G11 supervisor may already have indexed part or all).
    let sync = h
        .service
        .sync_history_fts_incremental(DEFAULT_FTS_INDEX_BATCH_SIZE)
        .unwrap();
    assert!(sync.cursor_event_id >= 2);

    // Inspect raw SQLite rows in `execution_timeline_events`: planted secret MUST NOT exist.
    let mut events = h
        .service
        .list_timeline_events_for_execution("exec-secret")
        .unwrap();
    events.extend(
        h.service
            .list_timeline_events_for_execution(&cli_run.id)
            .unwrap(),
    );
    assert!(events.len() >= 2);
    for ev in &events {
        assert!(!ev.summary.contains(planted_secret));
        assert!(!ev.payload_json.contains(planted_secret));
        assert!(!ev.identifiers_text.contains(planted_secret));
    }

    // Search FTS5 for the planted secret AND inspect raw SQLite file bytes: ZERO matches!
    let search = h
        .service
        .search_history_fts(&HistorySearchOptions::new(&h.project_id, planted_secret))
        .unwrap();
    assert!(
        search.hits.is_empty(),
        "planted secret must never be searchable in FTS5"
    );
    let fts_bytes = std::fs::read(h.service.history_fts_db_path().unwrap()).unwrap();
    let fts_lossy = String::from_utf8_lossy(&fts_bytes);
    assert!(
        !fts_lossy.contains(planted_secret),
        "planted secret bytes must never appear inside history-index.sqlite"
    );
}

#[test]
fn n207_single_convergence_point_captures_cli_and_all_host_events() {
    let h = Harness::new();

    // 1. CLI normalized event via TerminalRepository::append_event.
    let repo = TerminalRepository::new(h.service.database_path());
    repo.ensure_project_configs(&h.project_id, true).unwrap();
    let cli_run = repo
        .create_run(CreateTerminalRunRequest {
            project_id: h.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            origin: ExecutionOrigin::Pipeline,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: Some(CliBackend::Claude),
            model: Some("fixture".into()),
            pulsation_id: None,
            job_id: None,
            agent_run_id: None,
            llm_execution_id: None,
        })
        .unwrap();
    let exec_id = cli_run.id.as_str();
    repo.append_event(
        &cli_run.id,
        1,
        TerminalEventKind::Message,
        Some("stdout"),
        "Edited src/auth/login.rs cleanly",
    )
    .unwrap();

    // 2. Host permission refusal.
    h.service
        .record_permission_refusal(
            exec_id,
            &h.project_id,
            "default-code",
            "Code",
            "write_file:deploy/prod.yaml",
            None,
        )
        .unwrap();

    // 3. Host CLI subagent record.
    h.service
        .record_cli_subagent_event(
            exec_id,
            Some(&cli_run.id),
            CliBackend::Claude,
            "default-code",
            "Explore",
            "Scan routes",
            true,
            &h.clock.now().to_rfc3339(),
            None,
        )
        .unwrap();

    // 4. Host quota wait.
    h.service
        .park_execution_for_quota(
            exec_id,
            &h.project_id,
            CliBackend::Claude,
            "primary",
            Some("sess-1"),
            AdmissionPriority::Developer,
            Some(h.clock.now() + ChronoDuration::hours(2)),
            Some("5h"),
            true,
        )
        .unwrap();

    // 5. Host context compaction.
    h.service
        .record_context_compaction(
            exec_id,
            Some(&cli_run.id),
            "Code",
            CliBackend::Claude,
            h.clock.now(),
        )
        .unwrap();

    // 6. Host opt-in fallback switch.
    h.service
        .set_project_allowed_models(
            &h.project_id,
            &[
                (CliBackend::Claude, "claude-sonnet".into()),
                (CliBackend::Codex, "gpt-5-codex".into()),
            ],
        )
        .unwrap();
    h.service
        .set_agent_fallback_config(
            &h.project_id,
            "default",
            "default-code",
            &AgentFallbackConfigV1 {
                enabled: true,
                reserves: vec![AgentFallbackReserveV1 {
                    backend: "codex".into(),
                    model: "gpt-5-codex".into(),
                }],
            },
        )
        .unwrap();
    let eval = h
        .service
        .evaluate_agent_fallback(FallbackRequest {
            project_id: &h.project_id,
            pipeline_id: "default",
            execution_id: exec_id,
            agent_id: "default-code",
            current_backend: CliBackend::Claude,
            current_model: Some("claude-sonnet"),
            trigger: FallbackTrigger::QuotaExhausted,
            reset_at: None,
            auto_resume: false,
            config_override: None,
            permitted_switch_account_ids: Some(&[]),
        })
        .unwrap();
    assert!(matches!(eval, FallbackEvaluation::Switched { .. }));

    // All 6 sources converged into `execution_timeline_events`!
    let timeline = h
        .service
        .list_timeline_events_for_execution(exec_id)
        .unwrap();
    let kinds: Vec<TimelineEventKind> = timeline.iter().map(|ev| ev.kind).collect();
    assert!(kinds.contains(&TimelineEventKind::AssistantMessage));
    assert!(kinds.contains(&TimelineEventKind::PermissionRefusal));
    assert!(kinds.contains(&TimelineEventKind::Subagent));
    assert!(kinds.contains(&TimelineEventKind::QuotaWait));
    assert!(kinds.contains(&TimelineEventKind::Compaction));
    assert!(kinds.contains(&TimelineEventKind::FallbackSwitch));
    assert!(kinds.contains(&TimelineEventKind::Subagent));
}

#[test]
fn i43_rename_agent_preserves_identity_records_event_and_old_name_search_works_without_fts() {
    let h = Harness::new();
    let mut rng = DeterministicNameRng::new(42);
    let suggested = generate_agent_name(&mut rng);
    assert_eq!(suggested.as_str().split_whitespace().count(), 2);

    let fixed_id = AgentId::try_new("agent-cosmic-01").unwrap();
    let original_label = AgentLabel::try_new("Cosmic Behavior").unwrap();
    let registered = h
        .service
        .register_agent_identity(&h.project_id, "pipe-auth", &fixed_id, &original_label)
        .unwrap();
    assert_eq!(registered.agent_id, fixed_id);

    // Record an execution event while the agent is still called "Cosmic Behavior".
    h.service
        .append_timeline_event(&TimelineEventInput {
            execution_id: "exec-before-rename".into(),
            run_id: "run-before-rename".into(),
            project_id: h.project_id.clone(),
            agent_id: fixed_id.clone(),
            agent_label_at_event: None,
            sequence: 1,
            kind: TimelineEventKind::FileChange,
            occurred_at: h.clock.now().to_rfc3339(),
            tokens: TimelineTokenUsage::default(),
            summary: "Updated token validator".into(),
            payload: json!({ "path": "src/auth/validator.rs" }),
            identifiers: vec!["src/auth/validator.rs".into()],
        })
        .unwrap();

    // Rename "Cosmic Behavior" -> "Cloud".
    h.clock.advance(ChronoDuration::minutes(10));
    let new_label = AgentLabel::try_new("Cloud").unwrap();
    let renamed = h
        .service
        .rename_agent(
            &fixed_id,
            &new_label,
            Some("exec-before-rename"),
            Some("run-rename"),
        )
        .unwrap();
    assert_eq!(renamed.identity.agent_id, fixed_id);
    assert_eq!(renamed.identity.current_label, new_label);

    // Verify AgentLabelHistoryV1 contract (`all_labels` + `matches`).
    let history = h
        .service
        .agent_label_history(&fixed_id)
        .unwrap()
        .expect("label history");
    assert_eq!(history.all_labels().len(), 2);
    assert!(history.matches("Cosmic Behavior"));
    assert!(history.matches("Cloud"));

    // Verify FTS cache is completely absent, proving old-name search does NOT depend on FTS5!
    h.service.delete_history_fts_cache().unwrap();
    assert!(!h.service.history_fts_db_path().unwrap().exists());

    // Search by OLD name "Cosmic Behavior": finds the prior execution event AND the rename event,
    // and displays "Cloud (was: Cosmic Behavior)" on the historical event!
    let found_old = h
        .service
        .search_timeline_events_by_agent_name(&h.project_id, "Cosmic Behavior")
        .unwrap();
    assert_eq!(found_old.len(), 2);
    let prior = found_old
        .iter()
        .find(|ev| ev.run_id == "run-before-rename")
        .expect("prior run found by old name");
    assert_eq!(prior.agent_id, fixed_id);
    assert_eq!(prior.agent_label_at_event, "Cosmic Behavior");
    assert_eq!(
        prior.display_agent_label,
        format_agent_display_label("Cloud", "Cosmic Behavior")
    );
    assert_eq!(prior.display_agent_label, "Cloud (was: Cosmic Behavior)");
    assert!(
        found_old
            .iter()
            .any(|ev| ev.kind == TimelineEventKind::AgentRenamed),
        "rename must produce an AgentRenamed event in the agent's history"
    );

    // Searching by NEW name "Cloud" finds the exact same set of executions.
    let found_new = h
        .service
        .search_timeline_events_by_agent_name(&h.project_id, "Cloud")
        .unwrap();
    assert_eq!(found_new.len(), 2);
}

#[test]
fn i43_cross_pipeline_duplicate_agent_name_emits_amber_collision_warning() {
    let h = Harness::new();
    let label = AgentLabel::try_new("Orchestrator").unwrap();
    let id_a = AgentId::try_new("agent-pipe-a").unwrap();
    let id_b = AgentId::try_new("agent-pipe-b").unwrap();

    h.service
        .register_agent_identity(&h.project_id, "pipeline-alpha", &id_a, &label)
        .unwrap();
    assert!(
        h.service
            .detect_agent_name_collisions(&h.project_id)
            .unwrap()
            .is_empty()
    );

    // Same name in a DIFFERENT pipeline is permitted and produces an amber NameCollision warning (`N131`).
    h.service
        .register_agent_identity(&h.project_id, "pipeline-beta", &id_b, &label)
        .unwrap();
    let warnings = h
        .service
        .detect_agent_name_collisions(&h.project_id)
        .unwrap();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].code, "NameCollision");
    assert_eq!(warnings[0].severity, CollisionSeverity::Amber);
    assert_eq!(warnings[0].shared_label, "Orchestrator");
    assert_eq!(warnings[0].members.len(), 2);
}

#[test]
fn i44_fts5_calm_search_matches_file_paths_identifiers_and_rebuilds_identically() {
    let h = Harness::new();
    let agent_id = AgentId::try_new("agent-fts-test").unwrap();
    let label = AgentLabel::try_new("River Prism").unwrap();
    h.service
        .register_agent_identity(&h.project_id, "pipe-auth", &agent_id, &label)
        .unwrap();

    // Event 1: touches `src/auth/login.rs` and runs `cargo-test_1`.
    h.service
        .append_timeline_event(&TimelineEventInput {
            execution_id: "exec-login-morning".into(),
            run_id: "run-login-1".into(),
            project_id: h.project_id.clone(),
            agent_id: agent_id.clone(),
            agent_label_at_event: None,
            sequence: 1,
            kind: TimelineEventKind::FileChange,
            occurred_at: h.clock.now().to_rfc3339(),
            tokens: TimelineTokenUsage {
                input_tokens: 500,
                output_tokens: 120,
            },
            summary: "Updated login flow and ran cargo-test_1 on feat/f28-2d".into(),
            payload: json!({
                "path": "src/auth/login.rs",
                "branch": "feat/f28-2d",
                "commit": "40f160c",
                "content": "fixed token expiry in src/auth/login.rs and verified cargo-test_1"
            }),
            identifiers: vec![
                "src/auth/login.rs".into(),
                "cargo-test_1".into(),
                "feat/f28-2d".into(),
                "40f160c".into(),
            ],
        })
        .unwrap();

    // Event 2: unrelated execution (must NOT match `src/auth/login.rs`).
    h.service
        .append_timeline_event(&TimelineEventInput {
            execution_id: "exec-billing".into(),
            run_id: "run-billing-1".into(),
            project_id: h.project_id.clone(),
            agent_id: agent_id.clone(),
            agent_label_at_event: None,
            sequence: 1,
            kind: TimelineEventKind::DeveloperReply,
            occurred_at: h.clock.now().to_rfc3339(),
            tokens: TimelineTokenUsage::default(),
            summary: "Developer approved invoice export".into(),
            payload: json!({ "content": "Ship invoice CSV export" }),
            identifiers: vec!["src/billing/invoice.rs".into()],
        })
        .unwrap();

    // Sync incremental FTS5 index (live G11 supervisor may already have indexed part or all)
    // and confirm it is completely separate from ikore.db and Sky.
    let report = h
        .service
        .sync_history_fts_incremental(DEFAULT_FTS_INDEX_BATCH_SIZE)
        .unwrap();
    assert!(report.cursor_event_id >= 2);
    let fts_path = h.service.history_fts_db_path().unwrap();
    assert!(fts_path.exists());
    assert_ne!(fts_path, h.service.database_path());
    assert!(
        !fts_path.to_string_lossy().contains("sky"),
        "history FTS5 cache must never mix with Sky index files (N124)"
    );

    // Search by exact file path `src/auth/login.rs` (`I44` test criterion).
    let path_res = h
        .service
        .search_history_fts(&HistorySearchOptions::new(
            &h.project_id,
            "src/auth/login.rs",
        ))
        .unwrap();
    assert_eq!(path_res.status, HistorySearchStatus::Ready);
    assert_eq!(path_res.hits.len(), 1);
    assert_eq!(path_res.hits[0].execution_id, "exec-login-morning");

    // Search by hyphen+underscore identifier `cargo-test_1` kept intact as one token.
    let ident_res = h
        .service
        .search_history_fts(&HistorySearchOptions::new(&h.project_id, "cargo-test_1"))
        .unwrap();
    assert_eq!(ident_res.hits.len(), 1);
    assert_eq!(ident_res.hits[0].execution_id, "exec-login-morning");

    // Delete the FTS5 cache file: `search_history_fts` NEVER rebuilds inline on the caller thread
    // (`G11`); background indexing (either the live supervisor or an explicit step) reconstructs
    // the cache and returns IDENTICAL hits!
    h.service.delete_history_fts_cache().unwrap();

    let rebuild_report = h
        .service
        .step_history_fts_background(
            ikore_core::host::history_fts::DEFAULT_FTS_SUPERVISOR_MAX_BATCHES,
            ikore_core::host::history_fts::DEFAULT_FTS_SUPERVISOR_BATCH_SIZE,
        )
        .unwrap();
    assert!(rebuild_report.cursor_event_id >= 2);

    let rebuilt_res = h
        .service
        .search_history_fts(&HistorySearchOptions::new(
            &h.project_id,
            "src/auth/login.rs",
        ))
        .unwrap();
    assert_eq!(rebuilt_res.status, HistorySearchStatus::Ready);
    assert!(!rebuilt_res.partial);
    assert_eq!(rebuilt_res.hits.len(), path_res.hits.len());
    assert_eq!(rebuilt_res.hits[0].event_id, path_res.hits[0].event_id);
    assert_eq!(
        rebuilt_res.hits[0].execution_id,
        path_res.hits[0].execution_id
    );
}

#[test]
fn i50_deterministic_summary_and_companion_shared_quota_warning() {
    let h = Harness::new();
    let exec_id = "exec-quota-stopped";

    // Advance clock from 12:00 UTC to 10:03 UTC next day, and park execution until 15:00 UTC.
    h.clock
        .advance(ChronoDuration::hours(22) + ChronoDuration::minutes(3));
    let resume_at = h.clock.now() + ChronoDuration::hours(4) + ChronoDuration::minutes(57);
    h.service
        .park_execution_for_quota(
            exec_id,
            &h.project_id,
            CliBackend::Claude,
            "primary",
            Some("sess-q1"),
            AdmissionPriority::Developer,
            Some(resume_at),
            Some("5h"),
            true,
        )
        .unwrap();

    // Hold 4 files in `write_owners` (`V88`, `N35`).
    let db = rusqlite::Connection::open(h.service.database_path()).unwrap();
    for path in [
        "src/auth/login.rs",
        "src/auth/session.rs",
        "src/auth/token.rs",
        "tests/auth_tests.rs",
    ] {
        db.execute(
            "INSERT INTO write_owners(project, path_key, path, execution) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![&h.project_id, path, path, exec_id],
        )
        .unwrap();
    }
    drop(db);

    // Deterministic model-less summary matches exact English format (`I50`, `N133`).
    let summary = h
        .service
        .summarize_execution_deterministic(exec_id)
        .unwrap();
    assert_eq!(summary.state, DeterministicExecutionState::WaitingQuota);
    assert_eq!(summary.held_file_count, 4);
    assert_eq!(
        summary.summary_line,
        "Stopped at 10:03 by quota; resumes at 15:00; holds 4 files"
    );

    // Companion sharing the exhausted Claude/primary quota warns and suggests an allowed Codex alternative.
    h.service
        .set_project_allowed_models(
            &h.project_id,
            &[
                (CliBackend::Claude, "claude-sonnet".into()),
                (CliBackend::Codex, "gpt-5-codex".into()),
            ],
        )
        .unwrap();
    let warning = h
        .service
        .check_companion_quota_overlap(
            &h.project_id,
            CliBackend::Claude,
            "primary",
            CliBackend::Claude,
            "primary",
        )
        .unwrap()
        .expect("shared quota warning expected");
    assert_eq!(warning.exhausted_backend, CliBackend::Claude);
    assert_eq!(warning.alternatives.len(), 1);
    assert_eq!(warning.alternatives[0].backend, CliBackend::Codex);
    assert_eq!(warning.alternatives[0].model, "gpt-5-codex");
    assert!(warning.message.contains("Codex"));

    // Companion on a distinct quota bucket receives no warning.
    let no_warning = h
        .service
        .check_companion_quota_overlap(
            &h.project_id,
            CliBackend::Codex,
            "primary",
            CliBackend::Claude,
            "primary",
        )
        .unwrap();
    assert!(no_warning.is_none());
}

#[test]
fn n207_failure_pattern_aggregator_groups_repeated_errors_across_runs() {
    let h = Harness::new();
    let agent_id = AgentId::try_new("agent-pattern-check").unwrap();
    let label = AgentLabel::try_new("Flint Compass").unwrap();
    h.service
        .register_agent_identity(&h.project_id, "pipe-ci", &agent_id, &label)
        .unwrap();

    // Same failing test across 3 distinct runs with changing timestamps & line numbers.
    for (idx, line_no) in [(1, 41), (2, 57), (3, 88)] {
        h.clock.advance(ChronoDuration::minutes(2));
        h.service
            .append_timeline_event(&TimelineEventInput {
                execution_id: format!("exec-pat-{idx}"),
                run_id: format!("run-pat-{idx}"),
                project_id: h.project_id.clone(),
                agent_id: agent_id.clone(),
                agent_label_at_event: None,
                sequence: 1,
                kind: TimelineEventKind::Error,
                occurred_at: h.clock.now().to_rfc3339(),
                tokens: TimelineTokenUsage::default(),
                summary: format!(
                    "Test auth::refresh_token failed at line {line_no} ({})",
                    h.clock.now().to_rfc3339()
                ),
                payload: json!({ "exitCode": 101 }),
                identifiers: vec!["src/auth/refresh.rs".into()],
            })
            .unwrap();
    }

    // Two identical permission refusals across 2 runs.
    for idx in 1..=2 {
        h.service
            .record_permission_refusal(
                &format!("exec-ref-{idx}"),
                &h.project_id,
                agent_id.as_str(),
                "Flint Compass",
                "run_command:rm -rf dist",
                None,
            )
            .unwrap();
    }

    let patterns = h
        .service
        .aggregate_failure_patterns(&h.project_id, 2)
        .unwrap();
    assert_eq!(patterns.len(), 2);
    // Errors rank ahead of permission refusals (`severity_rank` 0 < 1).
    assert_eq!(patterns[0].event_kind, TimelineEventKind::Error);
    assert_eq!(patterns[0].occurrence_count, 3);
    assert_eq!(patterns[0].affected_runs.len(), 3);
    assert_eq!(patterns[1].event_kind, TimelineEventKind::PermissionRefusal);
    assert_eq!(patterns[1].occurrence_count, 2);
    assert_eq!(patterns[1].affected_runs.len(), 2);
}

#[test]
fn n207_large_batch_5660_events_uses_bounded_transactions_isolates_invalid_items_and_allows_concurrent_readers()
 {
    let h = Harness::new();
    let agent_id = AgentId::try_new("agent-batch-5660").unwrap();
    let total_valid: usize = 5_660;
    let now = h.clock.now().to_rfc3339();

    let mut inputs = Vec::with_capacity(total_valid + 2);
    for seq in 1..=total_valid {
        inputs.push(TimelineEventInput {
            execution_id: "exec-large-5660".into(),
            run_id: "run-large-5660".into(),
            project_id: h.project_id.clone(),
            agent_id: agent_id.clone(),
            agent_label_at_event: Some("Code".into()),
            sequence: seq as u64,
            kind: if seq % 50 == 0 {
                TimelineEventKind::ToolUse
            } else {
                TimelineEventKind::CommandRun
            },
            occurred_at: now.clone(),
            tokens: TimelineTokenUsage {
                input_tokens: 10,
                output_tokens: 5,
            },
            summary: format!("Step {seq} compiled module_{seq}.rs"),
            payload: json!({ "step": seq }),
            identifiers: vec![format!("src/mod_{seq}.rs")],
        });
    }
    // Lesson 1: inject 2 invalid items (empty execution_id, empty run_id) — must NOT abort the 5,660 valid items.
    inputs.push(TimelineEventInput {
        execution_id: String::new(),
        run_id: "run-bad-1".into(),
        project_id: h.project_id.clone(),
        agent_id: agent_id.clone(),
        agent_label_at_event: None,
        sequence: 1,
        kind: TimelineEventKind::Error,
        occurred_at: now.clone(),
        tokens: TimelineTokenUsage::default(),
        summary: "Invalid empty execution".into(),
        payload: json!({}),
        identifiers: Vec::new(),
    });
    inputs.push(TimelineEventInput {
        execution_id: "exec-large-5660".into(),
        run_id: String::new(),
        project_id: h.project_id.clone(),
        agent_id,
        agent_label_at_event: None,
        sequence: 1,
        kind: TimelineEventKind::Error,
        occurred_at: now,
        tokens: TimelineTokenUsage::default(),
        summary: "Invalid empty run".into(),
        payload: json!({}),
        identifiers: Vec::new(),
    });

    // Spawn a concurrent reader thread polling `list_timeline_events_for_execution` while
    // batched transactions commit; prove zero SQLITE_BUSY failures (counter-based, no wall clock).
    let done = Arc::new(AtomicBool::new(false));
    let reader_ok = Arc::new(AtomicUsize::new(0));
    let reader_err = Arc::new(AtomicUsize::new(0));
    let reader_service = h.service.clone();
    let done_clone = done.clone();
    let ok_clone = reader_ok.clone();
    let err_clone = reader_err.clone();

    let reader_handle = thread::spawn(move || {
        while !done_clone.load(Ordering::Relaxed) || ok_clone.load(Ordering::Relaxed) < 5 {
            match reader_service.list_timeline_events_for_execution("exec-large-5660") {
                Ok(_) => {
                    ok_clone.fetch_add(1, Ordering::Relaxed);
                }
                Err(_) => {
                    err_clone.fetch_add(1, Ordering::Relaxed);
                }
            }
            if ok_clone.load(Ordering::Relaxed) >= 200 && done_clone.load(Ordering::Relaxed) {
                break;
            }
        }
    });

    let report = h
        .service
        .append_timeline_batch(&inputs, DEFAULT_TIMELINE_BATCH_SIZE)
        .expect("batched write succeeds");
    done.store(true, Ordering::Relaxed);
    reader_handle.join().expect("reader thread joined");

    let max_expected_tx = inputs.len().div_ceil(DEFAULT_TIMELINE_BATCH_SIZE);
    assert_eq!(report.written, total_valid);
    assert_eq!(report.failed_items.len(), 2);
    assert!(
        report.transactions_opened <= max_expected_tx,
        "opened {} transactions, exceeding ceil(n/batch_size) = {max_expected_tx}",
        report.transactions_opened
    );
    assert!(
        reader_ok.load(Ordering::Relaxed) >= 5,
        "concurrent reader must complete multiple reads"
    );
    assert_eq!(
        reader_err.load(Ordering::Relaxed),
        0,
        "concurrent reader must never hit SQLITE_BUSY during batched timeline writes"
    );

    let stored = h
        .service
        .list_timeline_events_for_run("run-large-5660")
        .unwrap();
    assert_eq!(stored.len(), total_valid);
    assert_eq!(stored.first().unwrap().sequence, 1);
    assert_eq!(stored.last().unwrap().sequence, total_valid as u64);
}

#[test]
fn n207_recording_size_measurement_quiet_and_heavy_extremes() {
    let tmp = tempfile::tempdir().expect("temp measurement dir");
    let passthrough = |text: &str| Ok(text.to_owned());

    // Profile 1 — Quiet command (1 full hour, 1 short line/minute + 4 KiB prompt).
    let quiet_dir = recording_dir_for_run(tmp.path(), "measure-quiet-1h");
    let mut quiet =
        TimedRecordingWriter::create(&quiet_dir, "measure-quiet-1h", 1_765_840_000, 120, 40)
            .unwrap();
    let quiet_prompt = "P".repeat(4 * 1024);
    quiet.write_prompt(&quiet_prompt, passthrough).unwrap();
    for minute in 0..60u64 {
        quiet
            .append_frame(
                minute * 60_000,
                RecordedStream::Stdout,
                &format!("minute {minute:02}: waiting on verification step\n"),
                passthrough,
            )
            .unwrap();
    }
    quiet.close().unwrap();
    let quiet_total = TimedRecordingReader::open(&quiet_dir)
        .total_bytes()
        .unwrap();

    // Profile 2 — Active build/test stream (1 full hour, 10 lines/s = 36,000 frames × 120 B + 32 KiB prompt).
    let active_dir = recording_dir_for_run(tmp.path(), "measure-active-1h");
    let mut active =
        TimedRecordingWriter::create(&active_dir, "measure-active-1h", 1_765_840_000, 120, 40)
            .unwrap();
    let active_prompt = "C".repeat(32 * 1024);
    active.write_prompt(&active_prompt, passthrough).unwrap();
    let active_line = format!(
        "   Compiling crate_module_0001 v0.1.0 ({})\n",
        "a".repeat(79)
    );
    for i in 0..36_000u64 {
        active
            .append_frame(i * 100, RecordedStream::Stdout, &active_line, passthrough)
            .unwrap();
    }
    active.close().unwrap();
    let active_total = TimedRecordingReader::open(&active_dir)
        .total_bytes()
        .unwrap();

    // Profile 3 — Runaway continuous output (10 s real write at 1 MiB/s in 16 KiB chunks = 10 MiB raw,
    // measuring exact cast + seek overhead factor to project 1 full hour = 3,600 MiB raw).
    let heavy_dir = recording_dir_for_run(tmp.path(), "measure-runaway-10s");
    let mut heavy =
        TimedRecordingWriter::create(&heavy_dir, "measure-runaway-10s", 1_765_840_000, 120, 40)
            .unwrap();
    heavy.write_prompt(&active_prompt, passthrough).unwrap();
    let chunk_16k = format!("{}\n", "H".repeat(16 * 1024 - 1));
    for tick in 0..640u64 {
        heavy
            .append_frame(tick * 15, RecordedStream::Stdout, &chunk_16k, passthrough)
            .unwrap();
    }
    let heavy_10s_cast = heavy.cast_bytes_written();
    heavy.close().unwrap();
    let heavy_10s_total = TimedRecordingReader::open(&heavy_dir)
        .total_bytes()
        .unwrap();
    let heavy_10s_seek = std::fs::metadata(heavy_dir.join("seek.idx")).unwrap().len();
    let heavy_1h_projected = heavy_10s_total * 360;

    println!(
        "F28_2D_MEASURE quiet_1h_bytes={quiet_total} active_1h_bytes={active_total} heavy_10s_total={heavy_10s_total} heavy_10s_cast={heavy_10s_cast} heavy_10s_seek={heavy_10s_seek} heavy_1h_projected={heavy_1h_projected}"
    );

    assert!(quiet_total > 4 * 1024 && quiet_total < 64 * 1024);
    assert!(active_total > 4 * 1024 * 1024 && active_total < 16 * 1024 * 1024);
    assert!(heavy_10s_total >= 10 * 1024 * 1024);
}
