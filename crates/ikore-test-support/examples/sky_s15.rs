//! Full S15 concurrency benchmark (`5-Q11`, `2.7b`, `E12`, `4-Q70`).
//!
//! Exercises `s15-scenario.yaml` over real `SkyTransportHost` (`SkyListener` named pipe), real
//! `ikore-mcp` console bridges, 15 concurrent `cli_fixture` processes (1 bridge each), the
//! 60/20/20 operation script (`search` batches 1..3, `read_star`, `propose_stars`), parallel
//! 2,000-Star reindex, stage-boundary publications (`E11`), and a midpoint host Git commit (`E2`)
//! with real Ollama (`nomic-embed-text:137m-v1.5-fp16`).
//!
//! Run through `scripts/sky-baseline.ps1 -Phase s15-5000` or `-Phase s15-50000`.

use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::sky_host::app::SkyApp;
use ikore_core::sky_host::listener::{
    ListenerEvent, SkyListener, StepBinding, default_listener_limits,
};
use ikore_core::sky_host::ollama::{OLLAMA_BASE_URL, OllamaEmbeddingProvider};
use ikore_sky::index::{
    EmbeddingProvider, WordPieceTokenCounter, open_sky_index, pinned_embedding_model,
    rebuild_index_with_cause, reconcile_pending_embeddings, sky_index_artifact_paths,
    verify_model_digest,
};
use ikore_sky::observatory::{ConstellationId, StarKind};
use ikore_sky::search::{
    HashingEmbeddingProvider, HostSearchContext, SearchQueryType, WordTokenCounter,
};
use ikore_sky::tools::{
    ExecutionId, ExecutorSkyPolicy, MCP_PIPE_ENV, MCP_TOKEN_ENV, ProposeStarItem,
    ProposeStarsRequest, PublicationPhaseEvent, PublicationProbe, SkyCapability, StepRegistration,
    ToolErrorCode, publish_prepared_stage, sky_propose_stars,
};
use ikore_test_support::sky_bench::{
    self as bench, Result, metrics::percentile, scale::Scale, stable_id,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

const BRIDGE_WS_LIMIT_BYTES: u64 = 8 * 1024 * 1024;
const PUBLISH_GUARD_P95_LIMIT_MS: f64 = 50.0;
const E7_COSINE_MIN: f64 = 0.9999;

struct GuardTimingProbe {
    acquire_at: Option<Instant>,
    guard_ms: Vec<f64>,
}

impl GuardTimingProbe {
    fn new() -> Self {
        Self {
            acquire_at: None,
            guard_ms: Vec::new(),
        }
    }
}

impl PublicationProbe for GuardTimingProbe {
    fn record(&mut self, event: PublicationPhaseEvent) {
        match event {
            PublicationPhaseEvent::GuardAcquire => {
                self.acquire_at = Some(Instant::now());
            }
            PublicationPhaseEvent::GuardRelease => {
                if let Some(start) = self.acquire_at.take() {
                    self.guard_ms.push(start.elapsed().as_secs_f64() * 1_000.0);
                }
            }
            _ => {}
        }
    }
}

#[cfg(windows)]
fn current_process_working_set() -> (u64, u64) {
    #[repr(C)]
    #[allow(non_snake_case)]
    struct ProcessMemoryCounters {
        cb: u32,
        PageFaultCount: u32,
        PeakWorkingSetSize: usize,
        WorkingSetSize: usize,
        QuotaPeakPagedPoolUsage: usize,
        QuotaPagedPoolUsage: usize,
        QuotaPeakNonPagedPoolUsage: usize,
        QuotaNonPagedPoolUsage: usize,
        PagefileUsage: usize,
        PeakPagefileUsage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    let mut counters = std::mem::MaybeUninit::<ProcessMemoryCounters>::zeroed();
    let size = std::mem::size_of::<ProcessMemoryCounters>() as u32;
    // SAFETY: `GetCurrentProcess()` returns the valid current-process pseudo-handle and `counters`
    // points to writable memory of exact byte size `size`.
    let ok = unsafe {
        (*counters.as_mut_ptr()).cb = size;
        K32GetProcessMemoryInfo(GetCurrentProcess(), counters.as_mut_ptr(), size)
    };
    if ok != 0 {
        // SAFETY: K32GetProcessMemoryInfo returned non-zero and initialized all fields.
        let pmc = unsafe { counters.assume_init() };
        (pmc.WorkingSetSize as u64, pmc.PeakWorkingSetSize as u64)
    } else {
        (0, 0)
    }
}

#[cfg(not(windows))]
fn current_process_working_set() -> (u64, u64) {
    (0, 0)
}

fn git_ok(root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").current_dir(root).args(args).output()?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn cosine(a: &[f32], b: &[f32]) -> f64 {
    let mut dot = 0.0_f64;
    let mut na = 0.0_f64;
    let mut nb = 0.0_f64;
    for (&x, &y) in a.iter().zip(b) {
        let xf = f64::from(x);
        let yf = f64::from(y);
        dot += xf * yf;
        na += xf * xf;
        nb += yf * yf;
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

fn verify_batch_equivalence(
    provider: &mut dyn EmbeddingProvider,
    sample_texts: &[String],
) -> Result<(f64, Vec<f64>)> {
    let pin = pinned_embedding_model();
    let keep = provider
        .document_update_keep_alive()
        .unwrap_or("30m")
        .to_owned();
    let t_batch = Instant::now();
    let batched = provider
        .embed_batch(sample_texts, &keep)
        .map_err(|e| format!("batch embed failed: {e:?}"))?;
    let batch_ms = t_batch.elapsed().as_secs_f64() * 1_000.0;
    let mut min_cos = 1.0_f64;
    let mut cosines = Vec::with_capacity(sample_texts.len());
    for (idx, text) in sample_texts.iter().enumerate() {
        let single = provider
            .embed_batch(std::slice::from_ref(text), &keep)
            .map_err(|e| format!("single embed failed: {e:?}"))?;
        let c = cosine(&batched[idx], &single[0]);
        if c < min_cos {
            min_cos = c;
        }
        cosines.push(c);
    }
    let _ = pin;
    let _ = batch_ms;
    Ok((min_cos, cosines))
}

fn sibling_binary(name: &str) -> Result<PathBuf> {
    let profile_dir = env::current_exe()?
        .parent()
        .and_then(Path::parent)
        .ok_or("cannot locate Cargo profile directory")?
        .to_path_buf();
    let bin = profile_dir.join(format!("{name}{}", env::consts::EXE_SUFFIX));
    if !bin.is_file() {
        return Err(format!(
            "missing companion binary {}; build it in the same Cargo profile first",
            bin.display()
        )
        .into());
    }
    Ok(bin)
}

fn make_s15_corpus(target_stars: usize) -> Result<bench::Corpus> {
    // 6 Stars per Constellation: 834 -> 5,004 Stars (flat); 8,334 -> 50,004 Stars (HNSW > 50,000);
    // 30 -> 180 Stars (synthetic).
    let notes = target_stars.div_ceil(6).max(30);
    let clusters = (notes / 100).max(1);
    let cluster_size = 12usize.min(notes - 1);
    let edges = (notes * 3).max(clusters * cluster_size + 1);
    let scale = Scale {
        notes,
        stars_per_note: vec![6],
        degree: vec![2, 3, 4],
        clusters,
        cluster_size,
        edges,
        seed: 1500 + notes,
    };
    scale.generate()
}

fn full_worker_policy(worker_id: usize) -> ExecutorSkyPolicy {
    ExecutorSkyPolicy {
        executor_id: format!("s15-worker-{worker_id}"),
        host_context_only: false,
        capabilities: vec![
            SkyCapability::Search(SearchQueryType::Project),
            SkyCapability::Search(SearchQueryType::Feature),
            SkyCapability::Search(SearchQueryType::Docs),
            SkyCapability::ReadStar,
            SkyCapability::ProposeStarsUpsert(StarKind::Decision),
            SkyCapability::ProposeStarsUpsert(StarKind::Behavior),
        ],
        query_limit: 50,
        proposal_limit: 20,
    }
}

fn run_s15(
    phase: &str,
    target_stars: usize,
    use_real_ollama: bool,
    reindex_stars: usize,
) -> Result<Value> {
    let manifest = bench::manifest()?;
    let cli_fixture_bin = sibling_binary("cli_fixture")?;
    let ikore_mcp_bin = sibling_binary("ikore-mcp")?;
    let pin = pinned_embedding_model();

    let (host_ws_initial, _) = current_process_working_set();
    let workspace = tempfile::tempdir()?;
    let data_dir = tempfile::tempdir()?;
    let barrier_dir = tempfile::tempdir()?;

    // Initialize a real Git repository for the Observatory and midpoint host commit (`E2`).
    git_ok(workspace.path(), &["init", "-b", "main"])?;
    git_ok(workspace.path(), &["config", "user.name", "Sky S15"])?;
    git_ok(
        workspace.path(),
        &["config", "user.email", "s15@example.com"],
    )?;

    let corpus = make_s15_corpus(target_stars)?;
    corpus.render(workspace.path())?;
    fs::write(workspace.path().join("README.md"), "# S15 fixture\n")?;
    git_ok(
        workspace.path(),
        &["add", "README.md", "observatory/sky.toml"],
    )?;
    git_ok(
        workspace.path(),
        &["commit", "-m", "chore: seed S15 workspace"],
    )?;
    let initial_head = git_ok(workspace.path(), &["rev-parse", "HEAD"])?;

    let service = PersistenceService::initialize(data_dir.path())
        .map_err(|e| format!("PersistenceService init failed: {e:?}"))?;
    let project_id = service
        .create_project(CreateProjectRequest {
            workspace_path: workspace.path().to_string_lossy().into_owned(),
            name: Some(format!("Sky {phase}")),
        })
        .map_err(|e| format!("create_project failed: {e:?}"))?
        .project
        .id;

    let provider_for_host: Box<dyn EmbeddingProvider + Send> = if use_real_ollama {
        let mut ollama = OllamaEmbeddingProvider::new(OLLAMA_BASE_URL, pin.tag.clone())
            .map_err(|e| format!("Ollama provider init failed: {e:?}"))?;
        let digest = ollama
            .check_model_digest()
            .map_err(|e| format!("Ollama digest check failed: {e:?}"))?;
        verify_model_digest(&pin, &digest).map_err(|e| format!("Ollama digest mismatch: {e:?}"))?;
        Box::new(ollama)
    } else {
        Box::new(HashingEmbeddingProvider::with_digest(
            pin.manifest_sha256.clone(),
        ))
    };

    // Disable background embeddings on SkyApp so our explicit setup & 2,000-Star parallel reindex
    // measure every Ollama batch deterministically.
    let app = Arc::new(SkyApp::new_with(
        service.database_path(),
        Some(provider_for_host),
        false,
    ));
    app.attach_persistence(service.clone());

    let setup_t0 = Instant::now();
    app.ensure_project(&project_id, workspace.path())
        .map_err(|e| format!("ensure_project failed: {e:?}"))?;

    // Reconcile all corpus embeddings during setup with real Ollama (or deterministic in synthetic).
    let (model_digest, setup_embed_ms) = {
        let binding = app
            .transport()
            .tools()
            .binding(&project_id)
            .map_err(|e| format!("binding missing: {e:?}"))?;
        let generation = binding.generation();
        let t_emb = Instant::now();
        let digest = if use_real_ollama {
            let mut p = OllamaEmbeddingProvider::new(OLLAMA_BASE_URL, pin.tag.clone())
                .map_err(|e| format!("Ollama setup provider failed: {e:?}"))?;
            let d = p
                .check_model_digest()
                .map_err(|e| format!("digest failed: {e:?}"))?;
            verify_model_digest(&pin, &d).map_err(|e| format!("digest mismatch: {e:?}"))?;
            reconcile_pending_embeddings(
                binding.handle(),
                &generation,
                &pin,
                &mut WordPieceTokenCounter,
                &mut p,
            )
            .map_err(|e| format!("reconcile setup embeddings failed: {e:?}"))?;
            d
        } else {
            let mut p = HashingEmbeddingProvider::with_digest(pin.manifest_sha256.clone());
            reconcile_pending_embeddings(
                binding.handle(),
                &generation,
                &pin,
                &mut WordTokenCounter,
                &mut p,
            )
            .map_err(|e| format!("reconcile synthetic embeddings failed: {e:?}"))?;
            pin.manifest_sha256.clone()
        };
        app.transport()
            .tools()
            .publish_generation(&project_id, &generation)
            .map_err(|e| format!("publish setup generation failed: {e:?}"))?;
        (digest, t_emb.elapsed().as_secs_f64() * 1_000.0)
    };
    let setup_total_ms = setup_t0.elapsed().as_secs_f64() * 1_000.0;

    // Warm HNSW once if > 50,000 Stars so the timed S15 round measures steady-state concurrency.
    let star_count = corpus.facts.len();
    let hnsw_active = star_count > 50_000;
    if hnsw_active {
        let _ = app.run_companion_tool(
            &project_id,
            workspace.path(),
            "s15-hnsw-warmup",
            "warm-1",
            ikore_core::sky_host::app::COMPANION_SKY_SEARCH,
            &json!({"queries": [{"type": "project", "query": "outbound shipments district 0"}]}),
        );
    }

    let (host_ws_before_round, _) = current_process_working_set();

    // Start the REAL SkyListener named pipe server (`E4`, `FD4`).
    let rt = tokio::runtime::Runtime::new()?;
    let listener = rt.block_on(async {
        SkyListener::start(Arc::clone(app.transport()), default_listener_limits())
    })?;
    let pipe_name = listener.pipe_name().to_owned();

    // Open 15 distinct executions (one per `cli_fixture` process, `E2`, `E3`).
    let mut worker_tokens = Vec::with_capacity(15);
    let mut worker_exec_ids = Vec::with_capacity(15);
    let initial_gen_seq = app
        .transport()
        .tools()
        .binding(&project_id)
        .map_err(|e| format!("binding: {e:?}"))?
        .generation()
        .seq;

    for w in 0..15usize {
        let exec_id = ExecutionId(format!("s15-exec-{w:02}"));
        let policy = full_worker_policy(w);
        let context = HostSearchContext {
            project_id: project_id.clone(),
            branch_ref: "main".to_owned(),
            head_oid: initial_head.clone(),
            execution_id: exec_id.0.clone(),
            active_feature_constellation: None,
            required_context_paths: Vec::new(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        };
        let issued = app
            .transport()
            .open_step(
                StepRegistration::own_project(
                    exec_id.clone(),
                    &project_id,
                    policy.query_limit,
                    policy.proposal_limit,
                ),
                StepBinding { context, policy },
            )
            .map_err(|e| format!("open_step {w} failed: {e:?}"))?;
        app.transport()
            .pin_step_generation(&exec_id, &project_id, initial_gen_seq);
        worker_tokens.push(issued.plaintext_token);
        worker_exec_ids.push(exec_id);
    }

    // Prepare 2,000-Star reindex workload (`5-Q11`, `2.7b`): split across Constellations of 6
    // Stars each (well within the `OF-R02` per-Constellation Star cap).
    let reindex_count = reindex_stars.min(2_000);
    let mut reindex_notes: Vec<(String, String)> = Vec::new();
    let mut reindex_sample_texts: Vec<String> = Vec::new();
    let reindex_constellations = reindex_count.div_ceil(6);
    for c in 0..reindex_constellations {
        let rel = format!("features/s15-reindex-{c:03}.md");
        let cid = stable_id("con", &rel);
        let title = format!("S15 parallel reindex batch {c:03}");
        let mut md = format!(
            "---\ntype: feature\nid: {cid}\ntitle: {title}\n---\n\n## Purpose\n\nParallel reindex stress notes.\n\n## Behavior\n\n"
        );
        let start = c * 6;
        let end = ((c + 1) * 6).min(reindex_count);
        for i in start..end {
            let sid = stable_id("star", &format!("S15R-{i:05}"));
            let sentence = format!(
                "Parallel reindex checkpoint {i} verifies parcel routing capacity across lane {}.",
                i % 17
            );
            if reindex_sample_texts.len() < 32 {
                reindex_sample_texts
                    .push(format!("search_document: {title}\nBehavior\n{sentence}"));
            }
            md.push_str(&format!("> [!star] {sid} · decision\n> {sentence}\n\n"));
        }
        md.push_str("## Stars\n");
        reindex_notes.push((rel, md));
    }

    // Prepare 15 worker child processes (`cli_fixture --mode sky-s15`) with distinct Constellations
    // (districts 0..14) so their `propose_stars` calls don't collide on the same file.
    let start_barrier = barrier_dir.path().join("start.flag");
    let resume_after_commit = barrier_dir.path().join("after_commit.flag");
    let sample_star_ids: Vec<String> = corpus
        .facts
        .iter()
        .take(45)
        .map(|f| stable_id("star", &f.id))
        .collect();
    let sample_queries: Vec<String> = (0..15)
        .map(|d| format!("When are outbound shipments reviewed in district {d}?"))
        .collect();

    let mut children = Vec::with_capacity(15);
    let mut mid_done_files = Vec::with_capacity(15);
    for (w, worker_token) in worker_tokens.iter().enumerate().take(15) {
        let mid_done = barrier_dir.path().join(format!("mid_done_{w:02}.flag"));
        mid_done_files.push(mid_done.clone());
        let con_id = stable_id("con", &format!("features/district{w:05}.md"));
        let script = json!({
            "worker_id": w,
            "constellation_id": con_id,
            "star_ids": sample_star_ids,
            "queries": sample_queries,
            "rounds": 4,
            "start_barrier_file": start_barrier.to_string_lossy(),
            "mid_done_file": mid_done.to_string_lossy(),
            "resume_after_commit_file": resume_after_commit.to_string_lossy(),
        });
        let mut child = Command::new(&cli_fixture_bin)
            .args([
                "--mode",
                "sky-s15",
                "--mcp-binary",
                &ikore_mcp_bin.to_string_lossy(),
            ])
            .env(MCP_PIPE_ENV, &pipe_name)
            .env(MCP_TOKEN_ENV, worker_token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(script.to_string().as_bytes())?;
        }
        children.push(child);
    }

    // Give bridges a brief moment to complete MCP initialize handshake before lifting the barrier.
    thread::sleep(Duration::from_millis(400));

    // Parallel thread 1: 2,000-Star reindex + real Ollama batch embedding + E7 equivalence check.
    let stop_parallel = Arc::new(AtomicBool::new(false));
    let reindex_ws = workspace.path().to_path_buf();
    let reindex_data = data_dir.path().to_path_buf();
    let reindex_project = project_id.clone();
    let reindex_head = initial_head.clone();
    let reindex_metrics: Arc<Mutex<Value>> = Arc::new(Mutex::new(Value::Null));
    let reindex_metrics_out = Arc::clone(&reindex_metrics);
    let pin_reindex = pin.clone();
    let reindex_handle = thread::spawn(move || -> Result<()> {
        let t0 = Instant::now();
        let mut reindex_paths = Vec::with_capacity(reindex_notes.len());
        for (rel, md) in &reindex_notes {
            fs::write(reindex_ws.join("observatory").join(rel), md)?;
            reindex_paths.push(format!("observatory/{rel}"));
        }
        let mut handle = open_sky_index(&reindex_data.join("sky"), &reindex_project)
            .map_err(|e| format!("reindex open index failed: {e:?}"))?;
        let rebuilt_gen = rebuild_index_with_cause(
            &mut handle,
            &reindex_ws,
            "main",
            &reindex_head,
            &ikore_sky::events::SkyEventCause {
                kind: ikore_sky::events::SkyEventCauseKind::Reindex,
                paths: reindex_paths,
            },
        )
        .map_err(|e| format!("parallel 2000-star rebuild failed: {e:?}"))?;
        let rebuild_ms = t0.elapsed().as_secs_f64() * 1_000.0;
        let t_emb = Instant::now();
        let (min_cos, batch_size_used) = if use_real_ollama {
            let mut p = OllamaEmbeddingProvider::new(OLLAMA_BASE_URL, pin_reindex.tag.clone())
                .map_err(|e| format!("reindex ollama failed: {e:?}"))?;
            reconcile_pending_embeddings(
                &handle,
                &rebuilt_gen,
                &pin_reindex,
                &mut WordPieceTokenCounter,
                &mut p,
            )
            .map_err(|e| format!("reindex embed failed: {e:?}"))?;
            let (mc, _) = verify_batch_equivalence(&mut p, &reindex_sample_texts)?;
            (mc, 16usize)
        } else {
            let mut p = HashingEmbeddingProvider::with_digest(pin_reindex.manifest_sha256.clone());
            reconcile_pending_embeddings(
                &handle,
                &rebuilt_gen,
                &pin_reindex,
                &mut WordTokenCounter,
                &mut p,
            )
            .map_err(|e| format!("synthetic reindex embed failed: {e:?}"))?;
            let (mc, _) = verify_batch_equivalence(&mut p, &reindex_sample_texts)?;
            (mc, 16usize)
        };
        let embed_ms = t_emb.elapsed().as_secs_f64() * 1_000.0;
        *reindex_metrics_out
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = json!({
            "stars_reindexed": reindex_count,
            "rebuild_ms": rebuild_ms,
            "embed_ms": embed_ms,
            "ollama_batch_size": batch_size_used,
            "e7_sample_size": reindex_sample_texts.len(),
            "e7_min_cosine": min_cos,
            "e7_pass": min_cos >= E7_COSINE_MIN,
        });
        Ok(())
    });

    // Parallel thread 2: SQLite WAL contention probe (same 3-way read mix as Layer 2 S15-db, `2-Q3`).
    let wal_index_path = sky_index_artifact_paths(&data_dir.path().join("sky"), &project_id)
        .map_err(|e| format!("sky index path: {e:?}"))?[0]
        .clone();
    let wal_stop = Arc::clone(&stop_parallel);
    let wal_busy_callbacks = Arc::new(AtomicU64::new(0));
    let wal_lock_wait_us = Arc::new(AtomicU64::new(0));
    let wal_timeout_expirations = Arc::new(AtomicU64::new(0));
    let wal_busy_clone = Arc::clone(&wal_busy_callbacks);
    let wal_wait_clone = Arc::clone(&wal_lock_wait_us);
    let wal_timeout_clone = Arc::clone(&wal_timeout_expirations);
    let wal_star_ids = sample_star_ids.clone();
    let wal_read_ms: Arc<Mutex<Vec<f64>>> = Arc::new(Mutex::new(Vec::new()));
    let wal_read_fts_ms: Arc<Mutex<Vec<f64>>> = Arc::new(Mutex::new(Vec::new()));
    let wal_read_star_ms: Arc<Mutex<Vec<f64>>> = Arc::new(Mutex::new(Vec::new()));
    let wal_read_vec_ms: Arc<Mutex<Vec<f64>>> = Arc::new(Mutex::new(Vec::new()));
    let wal_read_clone = Arc::clone(&wal_read_ms);
    let wal_fts_clone = Arc::clone(&wal_read_fts_ms);
    let wal_star_clone = Arc::clone(&wal_read_star_ms);
    let wal_vec_clone = Arc::clone(&wal_read_vec_ms);
    let wal_handle = thread::spawn(move || {
        let mut local_ms = Vec::new();
        let mut fts_ms = Vec::new();
        let mut star_ms = Vec::new();
        let mut vec_ms = Vec::new();
        if let Ok(mut conn) = Connection::open(&wal_index_path) {
            let _ = conn.busy_timeout(Duration::from_secs(5));
            let busy_counter = Arc::clone(&wal_busy_clone);
            let wait_counter = Arc::clone(&wal_wait_clone);
            let _ = conn.busy_handler(Some(move |_tries| {
                let b0 = Instant::now();
                busy_counter.fetch_add(1, Ordering::Relaxed);
                thread::sleep(Duration::from_millis(1));
                wait_counter.fetch_add(b0.elapsed().as_micros() as u64, Ordering::Relaxed);
                true
            }));
            let mut iterations = 0usize;
            while !wal_stop.load(Ordering::Relaxed) {
                let kind = iterations % 3;
                let t0 = Instant::now();
                let res: rusqlite::Result<()> = match kind {
                    0 => conn
                        .prepare_cached(
                            "SELECT rowid FROM stars_fts WHERE stars_fts MATCH ?1 LIMIT 10",
                        )
                        .and_then(|mut s| {
                            s.query_map(["outbound"], |r| r.get::<_, i64>(0))?
                                .collect::<rusqlite::Result<Vec<_>>>()
                                .map(|_| ())
                        }),
                    1 => {
                        let id = &wal_star_ids[iterations % wal_star_ids.len()];
                        conn.prepare_cached(
                            "SELECT text FROM stars WHERE branch_ref='main' AND id=?1 AND to_generation IS NULL",
                        )
                        .and_then(|mut s| s.query_row([id], |r| r.get::<_, String>(0)))
                        .map(|_| ())
                    }
                    _ => {
                        let id = &wal_star_ids[iterations % wal_star_ids.len()];
                        conn.prepare_cached(
                            "SELECT vector FROM star_embeddings WHERE id=?1 LIMIT 1",
                        )
                        .and_then(|mut s| s.query_row([id], |r| r.get::<_, Vec<u8>>(0)))
                        .map(|_| ())
                    }
                };
                let ms = t0.elapsed().as_secs_f64() * 1_000.0;
                match res {
                    Ok(()) => {
                        local_ms.push(ms);
                        match kind {
                            0 => fts_ms.push(ms),
                            1 => star_ms.push(ms),
                            _ => vec_ms.push(ms),
                        }
                    }
                    Err(rusqlite::Error::SqliteFailure(err, _))
                        if err.code == rusqlite::ErrorCode::DatabaseBusy
                            || err.code == rusqlite::ErrorCode::DatabaseLocked =>
                    {
                        wal_timeout_clone.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(_) => {}
                }
                iterations += 1;
                thread::sleep(Duration::from_millis(10));
            }
        }
        *wal_read_clone.lock().unwrap_or_else(|e| e.into_inner()) = local_ms;
        *wal_fts_clone.lock().unwrap_or_else(|e| e.into_inner()) = fts_ms;
        *wal_star_clone.lock().unwrap_or_else(|e| e.into_inner()) = star_ms;
        *wal_vec_clone.lock().unwrap_or_else(|e| e.into_inner()) = vec_ms;
    });

    // Lift the synchronized launch barrier for all 15 workers!
    let round_t0 = Instant::now();
    fs::write(&start_barrier, b"go")?;

    // Wait until all 15 workers reach the midpoint (end of round 2 of 4).
    let midpoint_deadline = Instant::now() + Duration::from_secs(3600);
    loop {
        if mid_done_files.iter().all(|f| f.exists()) {
            break;
        }
        if Instant::now() > midpoint_deadline {
            return Err("timed out waiting for S15 workers to reach midpoint".into());
        }
        thread::sleep(Duration::from_millis(10));
    }

    // Midpoint parallel operations:
    // (a) Real stage publications measuring exact `E11` guard acquisition -> release time.
    let mut guard_probe = GuardTimingProbe::new();
    let mut publications_ok = 0usize;
    for stage_idx in 0..5usize {
        let pub_exec = ExecutionId(format!("s15-stage-pub-{stage_idx}"));
        let pub_policy = full_worker_policy(100 + stage_idx);
        let pub_con = ConstellationId(stable_id(
            "con",
            &format!("features/district{:05}.md", 15 + stage_idx),
        ));
        let pub_ctx = HostSearchContext {
            project_id: project_id.clone(),
            branch_ref: "main".to_owned(),
            head_oid: initial_head.clone(),
            execution_id: pub_exec.0.clone(),
            active_feature_constellation: None,
            required_context_paths: Vec::new(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        };
        let _tok = app
            .transport()
            .open_step(
                StepRegistration::own_project(
                    pub_exec.clone(),
                    &project_id,
                    pub_policy.query_limit,
                    pub_policy.proposal_limit,
                ),
                StepBinding {
                    context: pub_ctx.clone(),
                    policy: pub_policy.clone(),
                },
            )
            .map_err(|e| format!("open pub step: {e:?}"))?;
        let receipt = sky_propose_stars(
            app.transport().tools(),
            &pub_ctx,
            &pub_policy,
            &ProposeStarsRequest {
                items: vec![ProposeStarItem::Upsert {
                    key: format!("stage-pub-{stage_idx}"),
                    constellation: pub_con,
                    heading: "Behavior".to_owned(),
                    kind: StarKind::Decision,
                    text: format!(
                        "Stage boundary {stage_idx} records validated routing dispatch rule."
                    ),
                    coordinates: None,
                    also: Vec::new(),
                    lines: Vec::new(),
                    id: None,
                    base: None,
                }],
            },
            &format!("pub-call-{stage_idx}"),
        )
        .map_err(|e| format!("sky_propose_stars stage {stage_idx}: {e:?}"))?;
        if !receipt.accepted.is_empty() {
            let _ = publish_prepared_stage(app.transport().tools(), &pub_exec, &mut guard_probe)
                .map_err(|e| format!("publish_prepared_stage {stage_idx}: {e:?}"))?;
            publications_ok += 1;
        }
        app.transport().end_step(&pub_exec);
    }

    // (b) Real host Git commit on the SAME branch halfway through the round (`E2`: 0 tokens revoked!).
    fs::write(
        workspace.path().join("README.md"),
        "# S15 fixture\nMidpoint host commit.\n",
    )?;
    git_ok(workspace.path(), &["add", "README.md"])?;
    git_ok(
        workspace.path(),
        &["commit", "-m", "chore: S15 midpoint host commit"],
    )?;
    let midpoint_head = git_ok(workspace.path(), &["rev-parse", "HEAD"])?;
    app.mark_app_commit_head(&project_id, "main", &midpoint_head);
    let mut tokens_revoked_by_host_commit = 0usize;
    for (w, exec_id) in worker_exec_ids.iter().enumerate() {
        if app
            .transport()
            .authorize_step_token(exec_id, &worker_tokens[w])
            .is_err()
        {
            tokens_revoked_by_host_commit += 1;
        }
    }

    // Release workers for rounds 3..4 on their SAME tokens!
    fs::write(&resume_after_commit, b"go")?;

    // Collect all 15 worker outputs.
    let mut worker_reports = Vec::with_capacity(15);
    let mut all_bridge_search_ms = Vec::new();
    let mut all_bridge_read_ms = Vec::new();
    let mut all_bridge_propose_ms = Vec::new();
    let mut bridge_working_sets = Vec::new();
    let mut bridge_peak_working_sets = Vec::new();
    let mut total_sky_busy = 0u64;
    let mut total_token_revoked_worker = 0u64;
    let mut all_worker_errors = Vec::new();

    for (w, child) in children.into_iter().enumerate() {
        let out = child.wait_with_output()?;
        if !out.status.success() {
            return Err(format!(
                "S15 worker {w} exited {:?}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        let report: Value = serde_json::from_slice(&out.stdout)?;
        if let Some(arr) = report["search_ms"].as_array() {
            for v in arr {
                if let Some(ms) = v.as_f64() {
                    all_bridge_search_ms.push(ms);
                }
            }
        }
        if let Some(arr) = report["read_star_ms"].as_array() {
            for v in arr {
                if let Some(ms) = v.as_f64() {
                    all_bridge_read_ms.push(ms);
                }
            }
        }
        if let Some(arr) = report["propose_stars_ms"].as_array() {
            for v in arr {
                if let Some(ms) = v.as_f64() {
                    all_bridge_propose_ms.push(ms);
                }
            }
        }
        bridge_working_sets.push(report["bridge_working_set_bytes"].as_u64().unwrap_or(0));
        bridge_peak_working_sets.push(
            report["bridge_peak_working_set_bytes"]
                .as_u64()
                .unwrap_or(0),
        );
        total_sky_busy += report["sky_busy_refusals"].as_u64().unwrap_or(0);
        total_token_revoked_worker += report["token_revoked_errors"].as_u64().unwrap_or(0);
        if let Some(errs) = report["other_errors"].as_array() {
            for e in errs {
                all_worker_errors.push(format!("w{w}: {}", e.as_str().unwrap_or("")));
            }
        }
        worker_reports.push(report);
    }

    // Also publish each worker's prepared proposals at stage end, timing every `E11` guard!
    for exec_id in &worker_exec_ids {
        let _ = publish_prepared_stage(app.transport().tools(), exec_id, &mut guard_probe)
            .map_err(|e| format!("stage end publish {}: {e:?}", exec_id.0))?;
        publications_ok += 1;
        app.transport().end_step(exec_id);
    }

    // Stop WAL probe and wait for the 2,000-Star reindex thread to finish cleanly.
    stop_parallel.store(true, Ordering::Relaxed);
    let _ = wal_handle.join();
    reindex_handle
        .join()
        .map_err(|_| "reindex thread panicked")??;

    let round_elapsed_ms = round_t0.elapsed().as_secs_f64() * 1_000.0;
    let (host_ws_after_round, host_peak_ws) = current_process_working_set();

    // Collect listener events (`FD4` / `E4`) and shut down listener cleanly.
    let listener_events = listener.events();
    let mut listener_sky_busy = 0usize;
    let mut listener_served = 0usize;
    let mut listener_handshakes = 0usize;
    for ev in &listener_events {
        match ev {
            ListenerEvent::HandshakeAccepted { .. } => listener_handshakes += 1,
            ListenerEvent::CallServed { .. } => listener_served += 1,
            ListenerEvent::CallRefused {
                code: ToolErrorCode::SkyBusy,
                ..
            } => listener_sky_busy += 1,
            _ => {}
        }
    }
    rt.block_on(listener.shutdown());

    // Flush audit writer and read core-only search latencies (`total_us`) from `sky_search_traces`.
    thread::sleep(Duration::from_millis(300));
    let mut core_search_ms = Vec::new();
    let mut core_strategies = BTreeSet::new();
    let mut core_degraded = 0usize;
    if let Ok(db) = Connection::open(service.database_path())
        && let Ok(mut stmt) = db.prepare(
            "SELECT metrics_json, strategies_json, degraded FROM sky_search_traces WHERE project_id=?1",
        )
        && let Ok(rows) = stmt.query_map([&project_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
    {
        for row in rows.flatten() {
            if let Ok(m) = serde_json::from_str::<Value>(&row.0)
                && let Some(us) = m["total_us"].as_f64()
            {
                core_search_ms.push(us / 1_000.0);
            }
            if let Ok(strats) = serde_json::from_str::<Vec<String>>(&row.1) {
                for s in strats {
                    core_strategies.insert(s);
                }
            }
            if row.2.is_some() {
                core_degraded += 1;
            }
        }
    }

    let guard_p50 = percentile(&guard_probe.guard_ms, 50).unwrap_or(0.0);
    let guard_p95 = percentile(&guard_probe.guard_ms, 95).unwrap_or(0.0);
    let guard_max = guard_probe.guard_ms.iter().copied().fold(0.0_f64, f64::max);
    let bridge_ws_max_bytes = bridge_working_sets.iter().copied().max().unwrap_or(0);
    let bridge_peak_max_bytes = bridge_peak_working_sets.iter().copied().max().unwrap_or(0);
    let wal_samples = wal_read_ms
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let wal_fts_samples = wal_read_fts_ms
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let wal_star_samples = wal_read_star_ms
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let wal_vec_samples = wal_read_vec_ms
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let wal_p50 = percentile(&wal_samples, 50).unwrap_or(0.0);
    let wal_p95 = percentile(&wal_samples, 95).unwrap_or(0.0);
    let wal_p99 = percentile(&wal_samples, 99).unwrap_or(0.0);
    let wal_busy = wal_busy_callbacks.load(Ordering::Relaxed);
    let wal_lock_wait_ms = (wal_lock_wait_us.load(Ordering::Relaxed) as f64) / 1_000.0;
    let wal_timeouts = wal_timeout_expirations.load(Ordering::Relaxed);

    let reindex_val = reindex_metrics
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let e7_pass = reindex_val["e7_pass"].as_bool().unwrap_or(false);
    let e1_pass = bridge_peak_max_bytes > 0 && bridge_peak_max_bytes <= BRIDGE_WS_LIMIT_BYTES;
    let e2_pass = tokens_revoked_by_host_commit == 0 && total_token_revoked_worker == 0;
    let e11_pass = guard_p95 <= PUBLISH_GUARD_P95_LIMIT_MS;

    // Layer 2 S15-db WAL baseline reference (`2-Q3`).
    let l2_wal_read_p95_ms = if target_stars >= 50_000 { 0.548 } else { 0.216 };
    let wal_regressed_20pct =
        wal_timeouts > 0 || wal_busy > 0 || wal_p95 > l2_wal_read_p95_ms * 1.20;

    Ok(json!({
        "phase": phase,
        "decision": ["5-Q11", "E1", "E2", "E4", "E5", "E7", "E11", "E12", "2-Q3"],
        "manifest_sha256": manifest,
        "real_ollama": use_real_ollama,
        "model": pin.tag,
        "model_digest": model_digest,
        "corpus_stars": star_count,
        "hnsw_active": hnsw_active,
        "processes": 15,
        "bridges_per_process": 1,
        "setup_embed_ms": setup_embed_ms,
        "setup_total_ms": setup_total_ms,
        "round_elapsed_ms": round_elapsed_ms,
        "metrics_2_7b": {
            "1_search_bridge_ms": {
                "samples": all_bridge_search_ms.len(),
                "p50": percentile(&all_bridge_search_ms, 50),
                "p95": percentile(&all_bridge_search_ms, 95),
                "p99": percentile(&all_bridge_search_ms, 99),
            },
            "1_search_core_ms": {
                "samples": core_search_ms.len(),
                "p50": percentile(&core_search_ms, 50),
                "p95": percentile(&core_search_ms, 95),
                "p99": percentile(&core_search_ms, 99),
                "strategies": core_strategies,
                "degraded_count": core_degraded,
            },
            "1_read_star_bridge_ms": {
                "samples": all_bridge_read_ms.len(),
                "p50": percentile(&all_bridge_read_ms, 50),
                "p95": percentile(&all_bridge_read_ms, 95),
            },
            "1_propose_stars_bridge_ms": {
                "samples": all_bridge_propose_ms.len(),
                "p50": percentile(&all_bridge_propose_ms, 50),
                "p95": percentile(&all_bridge_propose_ms, 95),
            },
            "2_pool_and_fd4": {
                "search_max_concurrent": 4,
                "queue_timeout_ms": 2000,
                "listener_max_connections": 32,
                "listener_max_in_flight_per_connection": 4,
                "handshakes_accepted": listener_handshakes,
                "calls_served": listener_served,
            },
            "3_sqlite_wal": {
                "journal_mode": "WAL",
                "read_samples": wal_samples.len(),
                "read_p50_ms": wal_p50,
                "read_p95_ms": wal_p95,
                "read_p99_ms": wal_p99,
                "fts5_p50_ms": percentile(&wal_fts_samples, 50).unwrap_or(0.0),
                "fts5_p95_ms": percentile(&wal_fts_samples, 95).unwrap_or(0.0),
                "star_p50_ms": percentile(&wal_star_samples, 50).unwrap_or(0.0),
                "star_p95_ms": percentile(&wal_star_samples, 95).unwrap_or(0.0),
                "vector_p50_ms": percentile(&wal_vec_samples, 50).unwrap_or(0.0),
                "vector_p95_ms": percentile(&wal_vec_samples, 95).unwrap_or(0.0),
                "busy_callbacks": wal_busy,
                "lock_wait_ms": wal_lock_wait_ms,
                "busy_timeout_expirations": wal_timeouts,
                "layer2_s15db_wal_read_p95_ms": l2_wal_read_p95_ms,
                "layer2_s15db_wal_lock_wait_ms": 0.0,
                "regressed_20pct_reopen_2_q3": wal_regressed_20pct,
            },
            "4_publication_guard_e11": {
                "publications": publications_ok,
                "guard_samples": guard_probe.guard_ms.len(),
                "p50_ms": guard_p50,
                "p95_ms": guard_p95,
                "max_ms": guard_max,
                "target_p95_ms": PUBLISH_GUARD_P95_LIMIT_MS,
                "pass": e11_pass,
            },
            "5_ollama_reindex_e7": reindex_val,
            "6_memory_e1": {
                "bridge_working_set_bytes": bridge_working_sets,
                "bridge_peak_working_set_bytes": bridge_peak_working_sets,
                "bridge_max_working_set_bytes": bridge_ws_max_bytes,
                "bridge_max_peak_working_set_bytes": bridge_peak_max_bytes,
                "bridge_max_peak_mb": (bridge_peak_max_bytes as f64) / (1024.0 * 1024.0),
                "target_limit_bytes": BRIDGE_WS_LIMIT_BYTES,
                "pass": e1_pass,
                "host_working_set_initial_bytes": host_ws_initial,
                "host_working_set_before_round_bytes": host_ws_before_round,
                "host_working_set_after_round_bytes": host_ws_after_round,
                "host_ram_growth_during_round_bytes": host_ws_after_round.saturating_sub(host_ws_before_round),
                "host_peak_working_set_bytes": host_peak_ws,
            },
            "7_sky_busy_refusals_e4": {
                "worker_observed": total_sky_busy,
                "listener_observed": listener_sky_busy,
            },
            "8_host_commit_token_revocation_e2": {
                "midpoint_head_oid": midpoint_head,
                "host_check_revoked": tokens_revoked_by_host_commit,
                "worker_observed_revoked": total_token_revoked_worker,
                "pass": e2_pass,
            },
        },
        "worker_other_errors": all_worker_errors,
        "targets_summary": {
            "e1_bridge_ws_le_8mb": e1_pass,
            "e2_zero_tokens_revoked": e2_pass,
            "e7_batch_cosine_ge_09999": e7_pass,
            "e11_publish_guard_p95_le_50ms": e11_pass,
            "wal_no_20pct_regression": !wal_regressed_20pct,
            "all_targets_pass": e1_pass && e2_pass && e7_pass && e11_pass && !wal_regressed_20pct && all_worker_errors.is_empty(),
        },
    }))
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [phase, out] = args.as_slice() else {
        return Err("usage: sky_s15 <s15-5000|s15-50000|s15-synthetic> <output.json>".into());
    };
    let result = match phase.as_str() {
        "s15-5000" => run_s15("s15-5000", 5_000, true, 2_000)?,
        "s15-50000" => run_s15("s15-50000", 50_004, true, 2_000)?,
        "s15-synthetic" => run_s15("s15-synthetic", 180, false, 120)?,
        other => return Err(format!("unknown sky_s15 phase: {other}").into()),
    };
    fs::write(Path::new(out), serde_json::to_vec_pretty(&result)?)?;
    Ok(())
}
