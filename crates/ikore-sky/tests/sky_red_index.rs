//! Layer 3 red tests — Group 5: Incremental index, WAL journal (`2-Q5`), ratified prefixes (`2-Q2`), and scale (`SS-R01`–`SS-R04`, `SS-R11`, `E7`, `E8`, `E9`).

use std::path::{Path, PathBuf};

use ikore_sky::index::{
    EmbeddingProvider, EmbeddingQueueLane, IndexError, IndexErrorCode, IndexJournalMode,
    ScheduledEmbeddingJob, build_constellation_embedding_input, build_query_embedding_input,
    build_star_embedding_input, compute_scale_parameters, compute_sky_metrics,
    encode_and_validate_vector, fts5_search_stars, open_sky_index, pinned_embedding_model,
    prune_retired_generations, publish_generation_delta, ratified_embedding_prefixes,
    rebuild_index, relabel_generation_same_tree, run_embedding_scheduler, verify_model_digest,
};
use ikore_sky::observatory::{
    Constellation, ConstellationId, ConstellationType, Star, StarId, StarKind, StarRevisionBase,
};

fn fixtures_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

#[test]
#[ignore = "sky-red:4c:SS-R01"]
fn sky_red_ss_r01_rebuilds_index_from_markdown_and_isolates_generations_by_head() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let mut handle = open_sky_index(data_dir.path(), "proj-1").expect("open sky index");
    let gen1 =
        rebuild_index(&mut handle, &fixtures_root(), "main", "11111111").expect("rebuild gen 1");
    assert_eq!(gen1.project_id, "proj-1");
    assert_eq!(gen1.branch_ref, "main");
    assert_eq!(gen1.head_oid, "11111111");
    assert_eq!(gen1.format_version, 1);

    let gen2 =
        rebuild_index(&mut handle, &fixtures_root(), "main", "22222222").expect("rebuild gen 2");
    assert!(gen2.seq > gen1.seq);
}

#[test]
#[ignore = "sky-red:4c:SS-R02"]
fn sky_red_ss_r02_excludes_title_from_constellation_and_prefixes_star_with_title_and_heading() {
    let pin = pinned_embedding_model();
    let star = Star {
        id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()),
        constellation_id: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()),
        heading: "Stars".to_owned(),
        kind: StarKind::Behavior,
        text: "Shipping is included.".to_owned(),
        primary_coordinate: None,
        also: Vec::new(),
        lines: Vec::new(),
        base: StarRevisionBase("a".repeat(64)),
    };
    let con = Constellation {
        id: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()),
        relative_path: "billing/order.md".to_owned(),
        constellation_type: ConstellationType::Component,
        title: "Order billing".to_owned(),
        region: Some("src/billing".to_owned()),
        headings: vec!["Purpose".to_owned(), "Stars".to_owned()],
        stars: vec![star.clone()],
        lines: Vec::new(),
        human_notes: Some("Private human reminder.".to_owned()),
    };

    let star_proj =
        build_star_embedding_input("Order billing", &star, "proj-1", &pin, "v1").expect("star emb");
    assert_eq!(
        star_proj.normalized_text,
        "Order billing\nStars\nShipping is included."
    );

    let con_proj = build_constellation_embedding_input(&con, "proj-1", &pin, "v1")
        .expect("con emb")
        .expect("non-empty constellation projection");
    assert!(!con_proj.normalized_text.contains("Order billing"));
    assert!(!con_proj.normalized_text.contains("Private human reminder."));
}

#[test]
#[ignore = "sky-red:4c:SS-R03"]
fn sky_red_ss_r03_locks_ratified_2q2_nomic_prefixes_and_validates_f32_vectors_and_digest() {
    // Decision 2-Q2: exact Nomic prefixes locked as literals with colon and trailing space.
    let prefixes = ratified_embedding_prefixes();
    assert_eq!(prefixes.query, "search_query: ");
    assert_eq!(prefixes.document, "search_document: ");
    assert_eq!(
        build_query_embedding_input("how shipping is calculated"),
        "search_query: how shipping is calculated"
    );

    let pin = pinned_embedding_model();
    assert_eq!(pin.tag, "nomic-embed-text:137m-v1.5-fp16");
    assert_eq!(
        pin.manifest_sha256,
        "0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f"
    );
    assert_eq!(pin.dimension, 768);

    let mismatch = verify_model_digest(&pin, "ffffffffffffffff").expect_err("digest mismatch");
    assert_eq!(mismatch.code, IndexErrorCode::ModelDigestMismatch);

    let nan_err = encode_and_validate_vector(&[(10, vec![f32::NAN, 1.0])], 2)
        .expect_err("NaN vector must fail");
    assert_eq!(nan_err.code, IndexErrorCode::InvalidVector);
}

#[test]
#[ignore = "sky-red:4c:SS-R04"]
fn sky_red_ss_r04_fts5_searches_clean_star_fields_with_or_semantics_excluding_fp() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let mut handle = open_sky_index(data_dir.path(), "proj-1").expect("open sky index");
    let generation =
        rebuild_index(&mut handle, &fixtures_root(), "main", "11111111").expect("rebuild");

    let hits = fts5_search_stars(&handle, &generation, "shipping nonexistent_term", None)
        .expect("fts5 OR query");
    assert!(
        !hits.is_empty(),
        "OR semantics must match Star containing only `shipping`"
    );

    let fp_only_hits =
        fts5_search_stars(&handle, &generation, "subtotal_cents", None).expect("fts5 fp probe");
    assert!(
        fp_only_hits.is_empty(),
        "tokens present only in fp must not produce lexical hits"
    );
}

#[test]
#[ignore = "sky-red:4c:SS-R11"]
fn sky_red_ss_r11_computes_nearest_rank_p95_and_scale_parameters() {
    let ids: Vec<ConstellationId> = (0..100)
        .map(|i| ConstellationId(format!("con_{i:026}")))
        .collect();
    let metrics = compute_sky_metrics(&ids, &[], 50_000);
    let params = compute_scale_parameters(&metrics);
    assert_eq!(params.constellation_cap, 16);
    assert_eq!(params.ordinary_seeds, 3);
    assert_eq!(params.expansion_depth, 2);
    assert!(!params.use_hnsw, "A = 50,000 keeps exact flat scan");

    let metrics_above = compute_sky_metrics(&ids, &[], 50_001);
    let params_above = compute_scale_parameters(&metrics_above);
    assert!(
        params_above.use_hnsw,
        "A > 50,000 switches flat scan to HNSW"
    );
}

struct RecordingEmbeddingProvider {
    dispatched_batches: Vec<(Vec<String>, String)>,
    digest_checks: usize,
}

impl RecordingEmbeddingProvider {
    fn new() -> Self {
        Self {
            dispatched_batches: Vec::new(),
            digest_checks: 0,
        }
    }
}

impl EmbeddingProvider for RecordingEmbeddingProvider {
    fn embed_batch(
        &mut self,
        inputs: &[String],
        keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError> {
        self.dispatched_batches
            .push((inputs.to_vec(), keep_alive.to_owned()));
        Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
    }

    fn check_model_digest(&mut self) -> Result<String, IndexError> {
        self.digest_checks += 1;
        Ok("0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f".to_owned())
    }
}

#[test]
#[ignore = "sky-red:4c:E7"]
fn sky_red_e7_embedding_scheduler_batches_prioritizes_interactive_and_caches_queries() {
    // Background maintenance batch is queued BEFORE the interactive query; the injected fake
    // provider observes the real dispatch order so the interactive query must arrive first.
    let jobs = vec![
        ScheduledEmbeddingJob {
            lane: EmbeddingQueueLane::Background,
            inputs: (0..20)
                .map(|i| format!("search_document: doc {i}"))
                .collect(),
        },
        ScheduledEmbeddingJob {
            lane: EmbeddingQueueLane::Interactive,
            inputs: vec![
                "search_query: shipping".to_owned(),
                "search_query: shipping".to_owned(),
            ],
        },
    ];
    let mut provider = RecordingEmbeddingProvider::new();
    let report = run_embedding_scheduler(&jobs, 1024, 32, &mut provider).expect("scheduler report");

    assert!(
        !provider.dispatched_batches.is_empty(),
        "fake embedding provider must receive dispatched batches"
    );
    assert_eq!(
        provider.dispatched_batches[0].0,
        vec!["search_query: shipping".to_owned()],
        "interactive query must be dispatched ahead of queued background maintenance and deduplicated by LRU cache"
    );
    assert!(
        provider
            .dispatched_batches
            .iter()
            .skip(1)
            .all(|(batch, _)| batch.len() <= 16),
        "every background batch dispatched to the provider must respect the 16-input ceiling"
    );
    assert!(
        provider
            .dispatched_batches
            .iter()
            .all(|(_, keep_alive)| keep_alive == "30m"),
        "every provider call must pass keep_alive = 30m"
    );
    assert_eq!(provider.digest_checks, 1);
    assert_eq!(report.query_cache_hits, 1);
    assert_eq!(report.keep_alive, "30m");
}

#[test]
#[ignore = "sky-red:4c:E8"]
fn sky_red_e8_opens_sky_index_strictly_in_wal_with_no_delete_path() {
    // Decision 2-Q5 + Section 3.7: open sky/<project_id>.sqlite and verify PRAGMA journal_mode
    // directly with rusqlite instead of calling a self-inspecting helper.
    let data_dir = tempfile::tempdir().expect("tempdir");
    let handle = open_sky_index(data_dir.path(), "proj-1").expect("open separate sky sqlite");
    let expected_path = data_dir.path().join("sky").join("proj-1.sqlite");
    assert_eq!(handle.sqlite_path, expected_path);
    assert_eq!(handle.journal_mode, IndexJournalMode::Wal);
    assert!(
        handle.sqlite_path.exists(),
        "open_sky_index must create sky/<project_id>.sqlite on disk"
    );

    let conn = rusqlite::Connection::open(&handle.sqlite_path)
        .expect("open sky/<project_id>.sqlite directly via rusqlite");
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode;", [], |row| row.get(0))
        .expect("read PRAGMA journal_mode directly");
    assert_eq!(
        journal_mode.to_ascii_lowercase(),
        "wal",
        "Sky index must open strictly in WAL mode with no DELETE path"
    );
}

#[test]
#[ignore = "sky-red:4c:E9"]
fn sky_red_e9_generations_share_ranges_relabel_same_tree_and_preserve_pinned_reads() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let mut handle = open_sky_index(data_dir.path(), "proj-1").expect("open sky index");
    let g1 = rebuild_index(&mut handle, &fixtures_root(), "main", "aaaa1111").expect("gen 1");

    let (g2, reindexed) =
        relabel_generation_same_tree(&mut handle, &g1, "bbbb2222").expect("same-tree relabel");
    assert!(
        !reindexed,
        "host commit with unchanged tree must not reindex"
    );
    assert_eq!(g2.head_oid, "bbbb2222");

    let g3 = publish_generation_delta(
        &mut handle,
        &g2,
        "cccc3333",
        &[ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned())],
    )
    .expect("delta gen 3");

    let retained = prune_retired_generations(&mut handle, "main", 2, &[g1.seq])
        .expect("prune keeping 2 + pinned");
    assert!(retained.contains(&g1.seq), "pinned generation must stay");
    assert!(retained.contains(&g2.seq));
    assert!(retained.contains(&g3.seq));
}
