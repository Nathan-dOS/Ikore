use std::fs;

use rusqlite::Connection;

use crate::observatory::StarId;

use super::*;

#[path = "../../tests/support/published_observatory.rs"]
mod published_observatory;

const ORDER_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0C";
const TOMBSTONE: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0Z";

#[test]
fn rebuild_projects_live_tombstone_resolved_coordinates_and_checkout_metrics() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    published_observatory::seed_checkout(root.path());
    let mut handle = open_sky_index(data.path(), "proj-index").expect("initialize index");
    let original = rebuild_index(&mut handle, root.path(), "docs-trunk", "first").expect("index");
    let database = Connection::open(&handle.sqlite_path).expect("read persisted SQLite database");

    for table in [
        "sky_generations",
        "constellations",
        "stars",
        "star_coordinates",
        "lines",
        "stars_fts",
        "sky_metrics",
    ] {
        let count: usize = database
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .expect("count projected rows");
        assert!(count > 0, "{table} has data");
    }
    let tombstone: String = database
        .query_row(
            "SELECT state FROM stars WHERE id = ?1",
            [TOMBSTONE],
            |row| row.get(0),
        )
        .expect("retired id");
    assert_eq!(tombstone, "tombstone");
    let leaked: usize = database
        .query_row(
            "SELECT count(*) FROM stars_fts f JOIN stars s ON s.row_id = f.rowid WHERE s.id = ?1",
            [TOMBSTONE],
            |row| row.get(0),
        )
        .expect("check lexical suppression");
    assert_eq!(leaked, 0);
    let resolved: (String, Option<String>, bool, Option<usize>) = database
        .query_row(
            "SELECT symbol, resolved_symbol, pending_symbol_update, line FROM star_coordinates
         WHERE star_id = ?1 AND role = 'also' AND from_generation = ?2",
            rusqlite::params![ORDER_STAR, original.seq],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("relocated Rust symbol");
    assert_eq!(
        resolved,
        (
            "crate::billing::Order::total".to_owned(),
            Some("crate::billing::order::Order::total".to_owned()),
            true,
            Some(16),
        )
    );
    let checkout_metrics: (String, String, usize) = database.query_row(
        "SELECT files_by_language, lines_by_language, public_symbols FROM sky_metrics WHERE generation_seq = ?1",
        [original.seq], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).expect("checkout counters");
    assert!(checkout_metrics.0.contains("\"rust\""));
    assert!(checkout_metrics.1.contains("\"python\""));
    assert!(checkout_metrics.2 > 0);

    let source = root.path().join("src/billing/order.rs");
    let text = fs::read_to_string(&source).expect("source");
    fs::write(
        &source,
        text.replace(
            "self.subtotal_cents + self.shipping_cents",
            "self.subtotal_cents",
        ),
    )
    .expect("change code only");
    let edited = rebuild_index(&mut handle, root.path(), "docs-trunk", "second").expect("new head");
    let stale: (String, Option<usize>) = database.query_row(
        "SELECT state, line FROM star_coordinates WHERE star_id = ?1 AND role = 'also' AND from_generation = ?2",
        rusqlite::params![ORDER_STAR, edited.seq], |row| Ok((row.get(0)?, row.get(1)?)),
    ).expect("new Coordinate state");
    assert_eq!(stale, ("stale".to_owned(), None));
    assert!(
        !fts5_search_stars(
            &handle,
            &edited,
            "shipping",
            Some(&[StarId(ORDER_STAR.to_owned())])
        )
        .expect("Stale Star remains searchable")
        .is_empty()
    );
    let note = root.path().join("observatory/billing/order.md");
    let source = fs::read_to_string(&note).expect("billing note");
    fs::write(
        &note,
        source.replace("Verifies that an order total", "Verifies zebra order total"),
    )
    .expect("independent branch edit");
    let branch = rebuild_index(&mut handle, root.path(), "docs-topic", "branch-head")
        .expect("separate branch");
    assert!(
        fts5_search_stars(&handle, &original, "zebra", None)
            .expect("old HEAD")
            .is_empty()
    );
    assert!(
        fts5_search_stars(&handle, &edited, "zebra", None)
            .expect("other branch")
            .is_empty()
    );
    assert_eq!(
        fts5_search_stars(&handle, &branch, "zebra", None).expect("new branch")[0]
            .star_id
            .0,
        ORDER_STAR
    );
    let mut forged = branch.clone();
    forged.head_oid = "fake-head".to_owned();
    assert!(fts5_search_stars(&handle, &forged, "zebra", None).is_err());
}

#[test]
fn absent_or_empty_observatory_preserves_version_zero_and_rejects_unsupported_formats() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    let mut handle = open_sky_index(data.path(), "proj-empty").expect("index");
    let absent = rebuild_index(&mut handle, root.path(), "docs-trunk", "old-head")
        .expect("absent Observatory");
    assert_eq!(absent.format_version, 0);
    let observatory = root.path().join("observatory");
    fs::create_dir(&observatory).expect("empty Observatory");
    let empty = rebuild_index(&mut handle, root.path(), "docs-trunk", "another-head")
        .expect("empty Observatory");
    assert_eq!(empty.format_version, 0);
    assert!(
        fts5_search_stars(&handle, &empty, "stars", None)
            .expect("empty index")
            .is_empty()
    );
    fs::write(observatory.join("fixture.md"), "An incomplete Observatory.")
        .expect("file without manifest");
    let unsupported = rebuild_index(&mut handle, root.path(), "docs-trunk", "unsupported")
        .expect_err("manifest required");
    assert_eq!(
        unsupported.code,
        IndexErrorCode::UnsupportedObservatoryFormat
    );
    fs::write(observatory.join("sky.toml"), "format_version = 999\n")
        .expect("incompatible manifest");
    let unsupported = rebuild_index(&mut handle, root.path(), "docs-trunk", "incompatible")
        .expect_err("unknown format");
    assert_eq!(
        unsupported.code,
        IndexErrorCode::UnsupportedObservatoryFormat
    );
    assert_eq!(handle.active_generation, Some(empty));
}

#[test]
fn fts_quotes_operators_obeys_eligibility_and_breaks_ties_by_id() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    let mut handle = open_sky_index(data.path(), "project-fts").expect("index");
    let generation =
        rebuild_index(&mut handle, root.path(), "docs-trunk", "first").expect("generation");
    let database = Connection::open(&handle.sqlite_path).expect("write controlled index rows");
    for (id, state) in [
        ("star_b", "verified"),
        ("star_a", "verified"),
        ("star_c", "quarantined"),
        ("star_d", "tombstone"),
    ] {
        let row_id: i64 = database
            .query_row(
                "INSERT INTO stars(id, constellation_id, state, branch_ref, from_generation)
             VALUES (?1, 'con_test', ?2, ?3, ?4) RETURNING row_id",
                rusqlite::params![id, state, generation.branch_ref, generation.seq],
                |row| row.get(0),
            )
            .expect("insert test state");
        database
            .execute(
                "INSERT INTO stars_fts(rowid, title, heading, text) VALUES (?1, '', '', 'Near a')",
                [row_id],
            )
            .expect("write rows including invalid state as a counterexample");
    }
    let hits =
        fts5_search_stars(&handle, &generation, "NOT NEAR \"a\"", None).expect("quoted terms");
    assert_eq!(
        hits.iter()
            .map(|hit| hit.star_id.0.as_str())
            .collect::<Vec<_>>(),
        ["star_a", "star_b"]
    );
    assert_eq!(hits[0].bm25_score, hits[1].bm25_score);
    let eligible = [StarId("star_b".to_owned())];
    let filtered =
        fts5_search_stars(&handle, &generation, "near", Some(&eligible)).expect("allowed star");
    assert_eq!(filtered[0].star_id, eligible[0]);
    assert_eq!(filtered.len(), 1);
    assert!(
        fts5_search_stars(&handle, &generation, "near", Some(&[]))
            .expect("empty selector")
            .is_empty()
    );
    assert!(
        fts5_search_stars(&handle, &generation, "!?..", None)
            .expect("punctuation query")
            .is_empty()
    );
}

fn seed_lexical_star(
    database: &Connection,
    generation: &GenerationIdentity,
    id: &str,
    columns: [&str; 3],
) {
    let row_id: i64 = database
        .query_row(
            "INSERT INTO stars(id, constellation_id, state, branch_ref, from_generation)
             VALUES (?1, 'con_test', 'verified', ?2, ?3) RETURNING row_id",
            rusqlite::params![id, generation.branch_ref, generation.seq],
            |row| row.get(0),
        )
        .expect("insert Star");
    database
        .execute(
            "INSERT INTO stars_fts(rowid, title, heading, text) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![row_id, columns[0], columns[1], columns[2]],
        )
        .expect("index lexical columns");
}

#[test]
fn fts_scores_depend_only_on_the_pinned_generation_and_eligible_stars() {
    for population in ["branch", "generation", "scope"] {
        let root = tempfile::tempdir().expect("checkout");
        let data = tempfile::tempdir().expect("app data");
        let mut handle = open_sky_index(data.path(), "project-fts").expect("index");
        let pinned = rebuild_index(&mut handle, root.path(), "main", "first").expect("generation");
        let database = Connection::open(&handle.sqlite_path).expect("seed lexical rows");
        seed_lexical_star(&database, &pinned, "star_a", ["alpha", "alpha", ""]);
        seed_lexical_star(&database, &pinned, "star_b", ["", "", "beta filler"]);
        let ids = [StarId("star_a".into()), StarId("star_b".into())];
        let scope = (population == "scope").then_some(ids.as_slice());
        let before =
            fts5_search_stars(&handle, &pinned, "alpha beta", scope).expect("fixed corpus");
        assert_eq!(before[0].star_id, ids[0]);

        let other = match population {
            "branch" => rebuild_index(&mut handle, root.path(), "topic", "topic-head")
                .expect("publish branch"),
            "generation" => rebuild_index(&mut handle, root.path(), "main", "next")
                .expect("publish next generation"),
            _ => pinned.clone(),
        };
        for index in 0..10 {
            seed_lexical_star(
                &database,
                &other,
                &format!("star_pollution_{index}"),
                ["", "", "alpha"],
            );
        }
        assert_eq!(
            fts5_search_stars(&handle, &pinned, "alpha beta", scope).expect("pinned corpus"),
            before,
            "{population} must preserve both scores and order"
        );
        assert_eq!(
            fts5_search_stars(&handle, &other, "alpha", None)
                .expect("other corpus")
                .len(),
            if population == "scope" { 11 } else { 10 }
        );
    }
}

#[test]
fn fts_tokenizes_literal_or_queries_like_the_index() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    let mut handle = open_sky_index(data.path(), "project-fts").expect("index");
    let generation = rebuild_index(&mut handle, root.path(), "main", "first").expect("generation");
    let database = Connection::open(&handle.sqlite_path).expect("seed lexical rows");
    for (id, text) in [
        ("star_adjacent", "shipping total"),
        ("star_distant", "shipping for order total"),
        ("star_only", "shipping"),
        ("star_accent", "CAFÉ"),
        ("star_operator", "not near"),
        ("star_unrelated", "elsewhere"),
    ] {
        seed_lexical_star(&database, &generation, id, ["", "", text]);
    }
    let plain = fts5_search_stars(&handle, &generation, "shipping total cafe NOT NEAR", None)
        .expect("literal OR");
    assert_eq!(plain.len(), 5);
    assert_eq!(
        fts5_search_stars(
            &handle,
            &generation,
            "\"SHIPPING_total\" Shipping TOTAL café CAFE NOT NEAR",
            None,
        )
        .expect("normalized distinct terms"),
        plain
    );
    assert_eq!(
        fts5_search_stars(&handle, &generation, "shipping_total", None)
            .expect("underscore separates tokens")
            .len(),
        3
    );
}

struct FakeTokenizer;
impl DocumentTokenCounter for FakeTokenizer {
    fn count_content_tokens(
        &mut self,
        _pin: &EmbeddingModelPin,
        content: &str,
    ) -> Result<usize, IndexError> {
        Ok(content.split_whitespace().count().max(1))
    }
}

struct FixtureProvider {
    pin: EmbeddingModelPin,
    context_bytes: usize,
    seen: Vec<String>,
    context_errors: usize,
}

impl EmbeddingProvider for FixtureProvider {
    fn check_model_digest(&mut self) -> Result<String, IndexError> {
        Ok(self.pin.manifest_sha256.clone())
    }

    fn embed_batch(
        &mut self,
        inputs: &[String],
        keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError> {
        assert!(inputs.len() <= 16);
        assert_eq!(keep_alive, "30m");
        if inputs.iter().any(|input| input.len() > self.context_bytes) {
            self.context_errors += 1;
            return Err(IndexError {
                code: IndexErrorCode::ContextLimitExceeded,
                message: "fixture input exceeds context".to_owned(),
            });
        }
        self.seen.extend_from_slice(inputs);
        Ok(inputs
            .iter()
            .map(|input| {
                let mut vector = vec![0.0; self.pin.dimension];
                vector[input.len() % self.pin.dimension] = 1.0;
                vector
            })
            .collect())
    }
}

#[test]
fn reconciliation_embeds_only_changed_projection_and_replaces_old_digest() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    let note = published_observatory::seed_checkout(root.path());
    let mut handle = open_sky_index(data.path(), "project-emb").expect("index");
    let first = rebuild_index(&mut handle, root.path(), "docs-trunk", "first").expect("generation");
    let pin = pinned_embedding_model();
    let mut provider = FixtureProvider {
        pin: pin.clone(),
        context_bytes: 130,
        seen: Vec::new(),
        context_errors: 0,
    };
    let initial =
        reconcile_pending_embeddings(&handle, &first, &pin, &mut FakeTokenizer, &mut provider)
            .expect("first reconciliation");
    assert_eq!(initial, 5);
    assert!(provider.context_errors > 0);
    assert!(provider.seen.iter().all(|input| input.len() <= 130));

    provider.context_bytes = usize::MAX;
    provider.seen.clear();
    assert_eq!(
        reconcile_pending_embeddings(&handle, &first, &pin, &mut FakeTokenizer, &mut provider)
            .expect("warm cache"),
        0
    );
    assert!(provider.seen.is_empty());
    let new_note = fs::read_to_string(&note).expect("read note").replace(
        "Verifies that an order total",
        "Verifies that the cash amount",
    );
    fs::write(&note, new_note).expect("change one Star");
    let second =
        rebuild_index(&mut handle, root.path(), "docs-trunk", "second").expect("new generation");
    assert_eq!(
        reconcile_pending_embeddings(&handle, &second, &pin, &mut FakeTokenizer, &mut provider)
            .expect("reconcile only changed"),
        2,
        "One changed Star and its Constellation need new embeddings"
    );
    assert_eq!(provider.seen.len(), 2);
    assert!(
        provider
            .seen
            .iter()
            .all(|input| input.contains("cash amount"))
    );

    provider.seen.clear();
    let new_pin = EmbeddingModelPin {
        manifest_sha256: "f".repeat(64),
        ..pin
    };
    provider.pin = new_pin.clone();
    assert_eq!(
        reconcile_pending_embeddings(
            &handle,
            &second,
            &new_pin,
            &mut FakeTokenizer,
            &mut provider
        )
        .expect("reconcile new digest"),
        initial
    );
    let database = Connection::open(&handle.sqlite_path).expect("check cached versions");
    for table in ["star_embeddings", "constellation_embeddings"] {
        let digests: Vec<String> = database
            .prepare(&format!("SELECT DISTINCT model_digest FROM {table}"))
            .expect("inspect model identities")
            .query_map([], |row| row.get(0))
            .expect("query digests")
            .collect::<Result<_, _>>()
            .expect("read digests");
        assert_eq!(digests, std::slice::from_ref(&new_pin.manifest_sha256));
    }
}

#[test]
fn reconciliation_repairs_invalid_star_and_constellation_vectors_and_reuses_valid_ones() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    published_observatory::seed_checkout(root.path());
    let mut handle = open_sky_index(data.path(), "project-emb").expect("index");
    let generation = rebuild_index(&mut handle, root.path(), "main", "first").expect("generation");
    let pin = EmbeddingModelPin {
        dimension: 3,
        ..pinned_embedding_model()
    };
    let mut provider = FixtureProvider {
        pin: pin.clone(),
        context_bytes: usize::MAX,
        seen: Vec::new(),
        context_errors: 0,
    };
    assert_eq!(
        reconcile_pending_embeddings(
            &handle,
            &generation,
            &pin,
            &mut FakeTokenizer,
            &mut provider
        )
        .expect("seed valid cache"),
        5
    );
    let database = Connection::open(&handle.sqlite_path).expect("read stored vectors");
    let original = embedding_cache_snapshot(&database);
    let targets = [
        (
            "constellation_embeddings",
            "constellations",
            "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A",
        ),
        ("star_embeddings", "stars", ORDER_STAR),
    ];
    let inputs = targets.map(|(_, table, id)| {
        let content: String = database
            .query_row(
                &format!("SELECT embedding_text FROM {table} WHERE id = ?1"),
                [id],
                |row| row.get(0),
            )
            .expect("document input");
        build_document_embedding_input(&content)
    });
    for invalid in [
        vec![0; 12],
        [1.0_f32, 0.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
        [1.0_f32, 0.0, 0.0]
            .into_iter()
            .flat_map(f32::to_be_bytes)
            .collect(),
        [1.0_f32, 0.0, f32::NAN]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
        [1.0_f32, f32::INFINITY, 0.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
        [0.0_f32, 2.0, 0.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
    ] {
        for (table, _, id) in targets {
            assert_eq!(
                database
                    .execute(
                        &format!("UPDATE {table} SET vector = ?1 WHERE id = ?2"),
                        rusqlite::params![invalid, id]
                    )
                    .expect("damage stored vector"),
                1
            );
        }
        provider.seen.clear();
        assert_eq!(
            reconcile_pending_embeddings(
                &handle,
                &generation,
                &pin,
                &mut FakeTokenizer,
                &mut provider
            )
            .expect("repair only the damaged pair"),
            2
        );
        assert_eq!(provider.seen, inputs);
        assert_eq!(embedding_cache_snapshot(&database), original);
    }
}

fn embedding_cache_snapshot(database: &Connection) -> Vec<String> {
    database
        .prepare(
            "SELECT 'constellation ' || id || ' ' || model || ' ' || model_digest || ' ' ||
                cache_key_sha256 || ' ' || hex(vector) AS entry FROM constellation_embeddings
             UNION ALL
             SELECT 'star ' || id || ' ' || model || ' ' || model_digest || ' ' ||
                cache_key_sha256 || ' ' || hex(vector) FROM star_embeddings
             ORDER BY entry",
        )
        .expect("prepare cache snapshot")
        .query_map([], |row| row.get(0))
        .expect("query cache snapshot")
        .collect::<Result<_, _>>()
        .expect("read cache snapshot")
}

fn unavailable_fixture() -> IndexError {
    IndexError {
        code: IndexErrorCode::EmbeddingsUnavailable,
        message: "Fixture unavailable.".into(),
    }
}

struct AtomicReconciliationProvider<'a> {
    database: &'a Connection,
    root: &'a std::path::Path,
    digest: Option<&'a str>,
    fail_on_batch: Option<usize>,
    batches: usize,
}

impl AtomicReconciliationProvider<'_> {
    fn check_guards_are_free(&self) {
        self.database
            .execute_batch("BEGIN IMMEDIATE; ROLLBACK;")
            .expect("writer is free");
        let guard = crate::observatory::checkout_guard(self.root);
        assert!(guard.try_lock().is_ok(), "checkout must be free");
    }
}

impl EmbeddingProvider for AtomicReconciliationProvider<'_> {
    fn check_model_digest(&mut self) -> Result<String, IndexError> {
        self.check_guards_are_free();
        self.digest
            .map(str::to_owned)
            .ok_or_else(unavailable_fixture)
    }

    fn embed_batch(
        &mut self,
        inputs: &[String],
        keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError> {
        self.check_guards_are_free();
        assert_eq!(keep_alive, "30m");
        assert!(inputs.len() <= 16);
        self.batches += 1;
        if self.fail_on_batch == Some(self.batches) {
            return Err(unavailable_fixture());
        }
        Ok(inputs
            .iter()
            .map(|input| match input.as_str() {
                "search_document: beta" => vec![0.0, 1.0],
                "search_document: alpha " | "search_document: star" => vec![1.0, 0.0],
                _ => panic!("unexpected prefixed input: {input}"),
            })
            .collect())
    }
}

struct ExactFixtureTokenizer<'a> {
    pin: &'a EmbeddingModelPin,
    unavailable: bool,
}

impl DocumentTokenCounter for ExactFixtureTokenizer<'_> {
    fn count_content_tokens(
        &mut self,
        pin: &EmbeddingModelPin,
        content: &str,
    ) -> Result<usize, IndexError> {
        assert_eq!(pin, self.pin);
        if self.unavailable {
            return Err(unavailable_fixture());
        }
        match content {
            "alpha " => Ok(3),
            "beta" | "star" => Ok(1),
            _ => panic!("expected unprefixed content chunk: {content}"),
        }
    }
}

#[test]
fn reconciliation_replaces_a_model_only_after_all_batches_and_exact_counts_succeed() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    let mut handle = open_sky_index(data.path(), "project-emb").expect("index");
    let generation = rebuild_index(&mut handle, root.path(), "main", "first").expect("generation");
    let database = Connection::open(&handle.sqlite_path).expect("seed generation");
    database
        .execute(
            "INSERT INTO constellations(id, path, type, title, hash, section_bases_json,
                                    embedding_text, branch_ref, from_generation)
         VALUES ('con_test', 'test.md', 'decision', '', '', '{}', 'alpha beta', 'main', ?1)",
            [generation.seq],
        )
        .expect("seed a two-chunk document");
    for i in 0..17 {
        database.execute(
            "INSERT INTO stars(id, constellation_id, state, embedding_text, branch_ref, from_generation)
             VALUES (?1, 'con_test', 'verified', 'star', 'main', ?2)",
            rusqlite::params![format!("star_{i:02}"), generation.seq],
        ).expect("seed enough Stars for a second batch");
    }
    let old_pin = EmbeddingModelPin {
        dimension: 2,
        ..pinned_embedding_model()
    };
    let mut old_provider = FixtureProvider {
        pin: old_pin.clone(),
        context_bytes: usize::MAX,
        seen: Vec::new(),
        context_errors: 0,
    };
    assert_eq!(
        reconcile_pending_embeddings(
            &handle,
            &generation,
            &old_pin,
            &mut FakeTokenizer,
            &mut old_provider
        )
        .expect("cache previous model"),
        18
    );
    let old = embedding_cache_snapshot(&database);
    let pin = EmbeddingModelPin {
        tag: "new-fixture-model".into(),
        manifest_sha256: "f".repeat(64),
        max_context_tokens: 25,
        ..old_pin
    };
    for (digest, counter_unavailable, fail_on_batch, expected_batches, code) in [
        (
            Some("wrong"),
            false,
            None,
            0,
            IndexErrorCode::ModelDigestMismatch,
        ),
        (None, false, None, 0, IndexErrorCode::EmbeddingsUnavailable),
        (
            Some(pin.manifest_sha256.as_str()),
            true,
            None,
            1,
            IndexErrorCode::EmbeddingsUnavailable,
        ),
        (
            Some(pin.manifest_sha256.as_str()),
            false,
            Some(2),
            2,
            IndexErrorCode::EmbeddingsUnavailable,
        ),
    ] {
        let mut provider = AtomicReconciliationProvider {
            database: &database,
            root: root.path(),
            digest,
            fail_on_batch,
            batches: 0,
        };
        let mut tokenizer = ExactFixtureTokenizer {
            pin: &pin,
            unavailable: counter_unavailable,
        };
        assert_eq!(
            reconcile_pending_embeddings(&handle, &generation, &pin, &mut tokenizer, &mut provider)
                .expect_err("reject incomplete model replacement")
                .code,
            code
        );
        assert_eq!(provider.batches, expected_batches);
        assert_eq!(embedding_cache_snapshot(&database), old);
        assert_eq!(handle.active_generation.as_ref(), Some(&generation));
    }

    let mut provider = AtomicReconciliationProvider {
        database: &database,
        root: root.path(),
        digest: Some(&pin.manifest_sha256),
        fail_on_batch: None,
        batches: 0,
    };
    let mut tokenizer = ExactFixtureTokenizer {
        pin: &pin,
        unavailable: false,
    };
    assert_eq!(
        reconcile_pending_embeddings(&handle, &generation, &pin, &mut tokenizer, &mut provider)
            .expect("replace the old model"),
        18
    );
    assert_eq!(provider.batches, 2);
    let new = embedding_cache_snapshot(&database);
    assert_eq!(new.len(), old.len());
    assert!(new.iter().all(|entry| entry.contains(&pin.manifest_sha256)));
    let bytes: Vec<u8> = database
        .query_row(
            "SELECT vector FROM constellation_embeddings WHERE id = 'con_test'",
            [],
            |row| row.get(0),
        )
        .expect("read weighted little-endian vector");
    let expected: Vec<_> = [3.0_f64, 1.0]
        .into_iter()
        .flat_map(|weight| ((weight / 10.0_f64.sqrt()) as f32).to_le_bytes())
        .collect();
    assert_eq!(bytes, expected);
    assert_eq!(
        reconcile_pending_embeddings(&handle, &generation, &pin, &mut tokenizer, &mut provider)
            .expect("reuse the new cache"),
        0
    );
    assert_eq!(provider.batches, 2);
}

#[test]
fn relabel_delta_and_prune_preserve_visibility_ranges_and_strict_paths() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    let note = published_observatory::seed_checkout(root.path());
    let mut handle = open_sky_index(data.path(), "project-delta").expect("index");
    let original =
        rebuild_index(&mut handle, root.path(), "docs-trunk", "first").expect("generation");
    let db = Connection::open(&handle.sqlite_path).expect("read index");
    let counts = || -> Vec<i64> {
        [
            "constellations",
            "stars",
            "star_coordinates",
            "lines",
            "stars_fts",
        ]
        .iter()
        .map(|table| {
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .expect("read row count")
        })
        .collect()
    };
    let original_rows = counts();
    let (labeled, reindexed) =
        relabel_generation_same_tree(&mut handle, &original, "same-tree").expect("relabel");
    assert!(!reindexed);
    assert_eq!(counts(), original_rows);

    let changed = crate::observatory::ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
    let old_text = fs::read_to_string(&note).expect("load note");
    fs::write(
        &note,
        old_text.replace("Verifies that an order total", "Verifies that total zest"),
    )
    .expect("change one file");
    db.execute(
        "UPDATE sky_generations SET source_root = NULL WHERE generation_seq = ?1",
        [labeled.seq],
    )
    .expect("legacy generation without a saved path");
    let err = publish_generation_delta(
        &mut handle,
        &labeled,
        "third",
        std::slice::from_ref(&changed),
    )
    .expect_err("missing source root is explicit");
    assert_eq!(err.code, IndexErrorCode::IndexUnavailable);
    let new = publish_generation_delta_from_root(
        &mut handle,
        root.path(),
        &labeled,
        "third",
        std::slice::from_ref(&changed),
    )
    .expect("delta supplies root on docs-trunk");
    assert_eq!(new.branch_ref, "docs-trunk");
    let preserved: (usize, u64, Option<u64>) = db.query_row(
        "SELECT count(*), from_generation, to_generation FROM constellations WHERE path = 'billing/decisions.md'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).expect("validate shared decisions");
    assert_eq!(preserved, (1, original.seq, None));
    let changed_ranges: Vec<(u64, Option<u64>)> = db.prepare(
        "SELECT from_generation, to_generation FROM constellations WHERE id = ?1 ORDER BY from_generation",
    ).expect("query changed ranges").query_map([&changed.0], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("iterate ranges").collect::<Result<_, _>>().expect("read ranges");
    assert_eq!(
        changed_ranges,
        [(original.seq, Some(new.seq)), (new.seq, None)]
    );
    assert!(
        fts5_search_stars(&handle, &original, "zest", None)
            .expect("old generation")
            .is_empty()
    );
    assert!(
        !fts5_search_stars(&handle, &new, "zest", None)
            .expect("new generation")
            .is_empty()
    );
    assert_eq!(
        prune_retired_generations(&mut handle, "docs-trunk", 1, &[original.seq])
            .expect("retain pinned"),
        [original.seq, new.seq]
    );
    assert_eq!(
        prune_retired_generations(&mut handle, "docs-trunk", 1, &[]).expect("remove unpinned"),
        [new.seq]
    );
    let previous_projection_rows: usize = db
        .query_row(
            "SELECT count(*) FROM constellations WHERE to_generation = ?1",
            [new.seq],
            |row| row.get(0),
        )
        .expect("prune closed projection");
    assert_eq!(previous_projection_rows, 0);
    let shared_rows: usize = db.query_row(
        "SELECT count(*) FROM constellations WHERE path = 'billing/decisions.md' AND from_generation = ?1",
        [original.seq], |row| row.get(0),
    ).expect("shared projection survives deletion of its first generation");
    assert_eq!(shared_rows, 1);
    assert!(fts5_search_stars(&handle, &original, "shipping", None).is_err());
}

#[test]
fn explicit_delta_creates_moves_and_deletes_without_reading_unrelated_markdown() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    let note = published_observatory::seed_checkout(root.path());
    let mut handle = open_sky_index(data.path(), "explicit-delta").expect("index");
    let original =
        rebuild_index(&mut handle, root.path(), "docs-trunk", "first").expect("generation");
    let unrelated_file = root.path().join("observatory/billing/ignored.md");
    fs::write(unrelated_file, [0xff]).expect("unrelated unreadable document");
    let moved = root.path().join("observatory/billing/moved.md");
    fs::rename(note, &moved).expect("move existing note");
    let changed = crate::observatory::ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
    let new_id = crate::observatory::ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0H".to_owned());
    fs::write(root.path().join("observatory/billing/new.md"), format!(
        "---\ntype: decision\nid: {}\ntitle: New decision\n---\n\n## Context\n\nIntroduction.\n\n## Decision\n\nKeep the existing flow.\n\n## Consequences\n\nTeam remains informed.\n",
        new_id.0,
    )).expect("add note");
    let moved_gen = publish_generation_delta_with_paths(
        &mut handle,
        root.path(),
        &original,
        "new-head",
        &[
            ConstellationDelta::Upsert {
                id: changed.clone(),
                relative_path: "billing/moved.md".to_owned(),
            },
            ConstellationDelta::Upsert {
                id: new_id.clone(),
                relative_path: "billing/new.md".to_owned(),
            },
        ],
    )
    .expect("only read the supplied notes");
    assert!(moved_gen.seq > original.seq);
    let database = Connection::open(&handle.sqlite_path).expect("read the range");
    let active: Vec<String> = database
        .prepare("SELECT path FROM constellations WHERE to_generation IS NULL ORDER BY path")
        .expect("prepare projection query")
        .query_map([], |row| row.get(0))
        .expect("get active ranges")
        .collect::<Result<_, _>>()
        .expect("collect paths");
    assert_eq!(
        active,
        ["billing/decisions.md", "billing/moved.md", "billing/new.md"]
    );
    fs::remove_file(moved).expect("delete note");
    let removed = publish_generation_delta_with_paths(
        &mut handle,
        root.path(),
        &moved_gen,
        "removed",
        &[ConstellationDelta::Remove { id: changed }],
    )
    .expect("explicit deletion");
    assert!(
        fts5_search_stars(&handle, &removed, "shipping", None)
            .expect("search after removal")
            .is_empty()
    );
    assert!(
        !fts5_search_stars(&handle, &moved_gen, "shipping", None)
            .expect("pin before removal")
            .is_empty()
    );
}

fn open_symbols(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
) -> metrics::PublicSymbolTable {
    let database = Connection::open(&handle.sqlite_path).expect("read index");
    metrics::load_public_symbols(&database, generation).expect("load public symbols")
}

fn ready_rows(table: metrics::PublicSymbolTable) -> Vec<metrics::PublicSymbolRow> {
    match table {
        metrics::PublicSymbolTable::Ready(rows) => rows,
        metrics::PublicSymbolTable::Missing => panic!("the public symbol table is missing"),
    }
}

#[test]
fn public_symbol_rows_match_the_metric_count_and_take_the_most_specific_region() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    published_observatory::seed_checkout(root.path());
    let mut handle = open_sky_index(data.path(), "proj-symbols").expect("index");
    let generation = rebuild_index(&mut handle, root.path(), "docs-trunk", "first").expect("index");
    let database = Connection::open(&handle.sqlite_path).expect("read index");
    let counted: usize = database
        .query_row(
            "SELECT public_symbols FROM sky_metrics WHERE generation_seq = ?1",
            [generation.seq],
            |row| row.get(0),
        )
        .expect("metric count");
    let rows = ready_rows(open_symbols(&handle, &generation));
    assert!(counted > 0);
    assert_eq!(
        rows.len(),
        counted,
        "stored definitions and the metric agree"
    );
    assert!(rows.iter().all(|row| row.start_line <= row.end_line));
    assert!(rows.iter().any(|row| row.path == "src/billing/order.rs"));
    for row in &rows {
        let expected = if row.path.starts_with("src/billing/") {
            "src/billing".to_owned()
        } else {
            row.path
                .rsplit_once('/')
                .map_or_else(|| ".".to_owned(), |(folder, _)| folder.to_owned())
        };
        assert_eq!(row.region, expected, "region of {}", row.path);
    }
}

#[test]
fn region_is_the_longest_ancestor_region_else_the_own_folder() {
    let regions = vec![
        "src".to_owned(),
        "src/billing".to_owned(),
        "src/billing/tax".to_owned(),
        "docs/".to_owned(),
    ];
    let region = |path| metrics::symbol_region(path, &regions);
    assert_eq!(region("src/billing/tax/rate.rs"), "src/billing/tax");
    assert_eq!(region("src/billing/order.rs"), "src/billing");
    assert_eq!(region("src/main.rs"), "src");
    assert_eq!(region("docs/guide/index.md"), "docs");
    // A region that only shares a prefix is not an ancestor folder.
    assert_eq!(region("src/billing-extra/order.rs"), "src");
    assert_eq!(region("tools/gen/run.py"), "tools/gen");
    assert_eq!(region("build.rs"), ".");
    assert_eq!(metrics::symbol_region("lib/a.rs", &[]), "lib");
    assert_eq!(metrics::symbol_region("lib/a.rs", &[".".to_owned()]), ".");
}

#[test]
fn an_index_without_symbol_rows_is_missing_never_zero_percent() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    published_observatory::seed_checkout(root.path());
    let mut handle = open_sky_index(data.path(), "proj-old-index").expect("index");
    let generation = rebuild_index(&mut handle, root.path(), "docs-trunk", "first").expect("index");
    assert!(!ready_rows(open_symbols(&handle, &generation)).is_empty());
    let database = Connection::open(&handle.sqlite_path).expect("write index");
    database
        .execute("DELETE FROM sky_public_symbols", [])
        .expect("simulate an index built before the table existed");
    assert_eq!(
        open_symbols(&handle, &generation),
        metrics::PublicSymbolTable::Missing
    );
    database
        .execute("DROP TABLE sky_public_symbols", [])
        .expect("drop the table");
    let reopened = open_sky_index(data.path(), "proj-old-index").expect("reopen creates the table");
    assert_eq!(
        open_symbols(&reopened, &generation),
        metrics::PublicSymbolTable::Missing
    );
}

#[test]
fn a_checkout_without_public_symbols_is_ready_and_empty() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    let mut handle = open_sky_index(data.path(), "proj-no-code").expect("index");
    let generation = rebuild_index(&mut handle, root.path(), "docs-trunk", "first").expect("empty");
    assert_eq!(
        open_symbols(&handle, &generation),
        metrics::PublicSymbolTable::Ready(Vec::new())
    );
}

#[test]
fn symbol_rows_share_ranges_across_deltas_and_close_when_a_definition_disappears() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    published_observatory::seed_checkout(root.path());
    let mut handle = open_sky_index(data.path(), "proj-symbol-delta").expect("index");
    let original =
        rebuild_index(&mut handle, root.path(), "docs-trunk", "first").expect("generation");
    let before = ready_rows(open_symbols(&handle, &original));
    let changed = crate::observatory::ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());

    let code = root.path().join("src/billing/order.rs");
    let original_code = fs::read_to_string(&code).expect("read code");
    fs::write(
        &code,
        format!("{original_code}\npub fn shipping_surcharge() -> i64 {{\n    7\n}}\n"),
    )
    .expect("add a public definition");
    let added = publish_generation_delta_from_root(
        &mut handle,
        root.path(),
        &original,
        "second",
        std::slice::from_ref(&changed),
    )
    .expect("delta with a new definition");
    let with_extra = ready_rows(open_symbols(&handle, &added));
    assert_eq!(with_extra.len(), before.len() + 1);
    let new_row = with_extra
        .iter()
        .find(|row| row.locator.ends_with("shipping_surcharge"))
        .expect("the new public symbol");
    assert_eq!(new_row.region, "src/billing");
    assert_eq!(
        ready_rows(open_symbols(&handle, &original)),
        before,
        "the previous generation still sees its own definitions"
    );
    let database = Connection::open(&handle.sqlite_path).expect("read ranges");
    let shared: usize = database
        .query_row(
            "SELECT count(*) FROM sky_public_symbols
             WHERE from_generation = ?1 AND to_generation IS NULL",
            [original.seq],
            |row| row.get(0),
        )
        .expect("unchanged definitions keep their first generation");
    assert_eq!(shared, before.len());

    fs::write(&code, &original_code).expect("remove the definition again");
    let removed = publish_generation_delta_from_root(
        &mut handle,
        root.path(),
        &added,
        "third",
        std::slice::from_ref(&changed),
    )
    .expect("delta without the definition");
    assert_eq!(ready_rows(open_symbols(&handle, &removed)), before);
    let closed: Option<u64> = database
        .query_row(
            "SELECT to_generation FROM sky_public_symbols WHERE locator LIKE '%shipping_surcharge'",
            [],
            |row| row.get(0),
        )
        .expect("closed range");
    assert_eq!(closed, Some(removed.seq));
    assert_eq!(ready_rows(open_symbols(&handle, &added)), with_extra);

    prune_retired_generations(&mut handle, "docs-trunk", 1, &[]).expect("prune");
    let leftovers: usize = database
        .query_row(
            "SELECT count(*) FROM sky_public_symbols WHERE locator LIKE '%shipping_surcharge'",
            [],
            |row| row.get(0),
        )
        .expect("count pruned rows");
    assert_eq!(
        leftovers, 0,
        "a definition no live generation sees is deleted"
    );
    assert_eq!(ready_rows(open_symbols(&handle, &removed)), before);
}

#[test]
fn every_live_star_stores_its_revision_base_and_old_indexes_gain_the_column() {
    let root = tempfile::tempdir().expect("checkout");
    let data = tempfile::tempdir().expect("app data");
    published_observatory::seed_checkout(root.path());
    let mut handle = open_sky_index(data.path(), "proj-bases").expect("index");
    let generation = rebuild_index(&mut handle, root.path(), "docs-trunk", "first").expect("index");
    let parsed = crate::observatory::load_observatory_snapshot(root.path()).expect("parse notes");
    let database = Connection::open(&handle.sqlite_path).expect("read index");
    let mut checked = 0;
    for star in parsed.constellations.iter().flat_map(|c| &c.stars) {
        let stored: Option<String> = database
            .query_row(
                "SELECT base FROM stars WHERE id = ?1 AND from_generation = ?2",
                rusqlite::params![star.id.0, generation.seq],
                |row| row.get(0),
            )
            .expect("stored star");
        assert_eq!(stored.as_deref(), Some(star.base.0.as_str()));
        checked += 1;
    }
    assert!(checked >= 3);

    database
        .execute("ALTER TABLE stars DROP COLUMN base", [])
        .expect("simulate an index created before the column existed");
    let reopened = open_sky_index(data.path(), "proj-bases").expect("reopening adds the column");
    let missing: usize = database
        .query_row(
            "SELECT count(*) FROM stars WHERE base IS NULL AND state <> 'tombstone'",
            [],
            |row| row.get(0),
        )
        .expect("old rows have no base");
    assert_eq!(missing, checked);
    let mut reopened = reopened;
    let rebuilt = rebuild_index(&mut reopened, root.path(), "docs-trunk", "second")
        .expect("rebuild fills it");
    let unfilled: usize = database
        .query_row(
            "SELECT count(*) FROM stars WHERE base IS NULL AND state <> 'tombstone'
               AND from_generation = ?1",
            [rebuilt.seq],
            |row| row.get(0),
        )
        .expect("rebuilt rows");
    assert_eq!(unfilled, 0);
}

#[test]
fn remove_delta_preserves_canonical_tombstones_through_rebuild_and_prune() {
    use crate::observatory::{ConstellationId, ObservatoryErrorCode, load_observatory_snapshot};

    for explicit in [true, false] {
        let root = tempfile::tempdir().expect("checkout");
        let data = tempfile::tempdir().expect("app data");
        let note = published_observatory::seed_checkout(root.path());
        let original_note = fs::read_to_string(&note).expect("original note");
        let mut handle = open_sky_index(data.path(), "project-delta").expect("index");
        let original = rebuild_index(&mut handle, root.path(), "main", "first").expect("original");
        let database = Connection::open(&handle.sqlite_path).expect("read projection");
        let visible_stars = |generation: &GenerationIdentity| -> Vec<(String, String, String)> {
            database
                .prepare(
                    "SELECT id, constellation_id, state FROM stars
                     WHERE branch_ref = ?1 AND from_generation <= ?2
                       AND (to_generation IS NULL OR to_generation > ?2) ORDER BY id",
                )
                .expect("visible projection")
                .query_map(
                    rusqlite::params![generation.branch_ref, generation.seq],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .expect("query visible Stars")
                .collect::<Result<_, _>>()
                .expect("read visible Stars")
        };
        let changed = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".into());
        let tombstone = (
            TOMBSTONE.to_owned(),
            changed.0.clone(),
            "tombstone".to_owned(),
        );
        let original_stars = visible_stars(&original);
        assert!(original_stars.contains(&tombstone));
        let original_hits = fts5_search_stars(&handle, &original, "shipping", None).expect("first");
        assert!(!original_hits.is_empty());

        fs::remove_file(&note).expect("remove the Constellation");
        let unrelated = root.path().join("observatory/billing/ignored.md");
        fs::write(&unrelated, [0xff]).expect("unrelated invalid Markdown");
        let removed = if explicit {
            publish_generation_delta_with_paths(
                &mut handle,
                root.path(),
                &original,
                "removed",
                &[ConstellationDelta::Remove { id: changed }],
            )
        } else {
            publish_generation_delta(&mut handle, &original, "removed", &[changed])
        }
        .expect("publish removal without reading unrelated notes");
        let delta_stars = visible_stars(&removed);
        assert!(
            delta_stars.contains(&tombstone),
            "explicit removal: {explicit}"
        );
        assert!(!delta_stars.iter().any(|(id, _, _)| id == ORDER_STAR));
        assert!(
            fts5_search_stars(&handle, &removed, "shipping", None)
                .expect("after removal")
                .is_empty()
        );

        fs::remove_file(unrelated).expect("allow complete reconstruction");
        let rebuilt = rebuild_index(&mut handle, root.path(), "main", "rebuilt").expect("rebuild");
        assert_eq!(visible_stars(&rebuilt), delta_stars);
        assert_eq!(
            prune_retired_generations(&mut handle, "main", 1, &[original.seq])
                .expect("prune with a pin"),
            [original.seq, rebuilt.seq]
        );
        assert_eq!(visible_stars(&original), original_stars);
        assert_eq!(
            fts5_search_stars(&handle, &original, "shipping", None).expect("pinned old reads"),
            original_hits
        );
        assert_eq!(visible_stars(&rebuilt), delta_stars);
        assert_eq!(
            prune_retired_generations(&mut handle, "main", 1, &[]).expect("release pin and prune"),
            [rebuilt.seq]
        );
        assert!(fts5_search_stars(&handle, &original, "shipping", None).is_err());
        assert!(visible_stars(&rebuilt).contains(&tombstone));

        fs::write(&note, original_note.replace(ORDER_STAR, TOMBSTONE)).expect("reuse retired ID");
        let errors = load_observatory_snapshot(root.path()).expect_err("canonical ID was retired");
        assert_eq!(errors.code, ObservatoryErrorCode::RetiredStar);
        let reused = ConstellationId(tombstone.1.clone());
        assert!(
            publish_generation_delta_with_paths(
                &mut handle,
                root.path(),
                &rebuilt,
                "reuse",
                &[ConstellationDelta::Upsert {
                    id: reused,
                    relative_path: "billing/order.md".into(),
                }],
            )
            .is_err()
        );
        assert!(rebuild_index(&mut handle, root.path(), "main", "reuse").is_err());
        assert_eq!(handle.active_generation, Some(rebuilt));
    }
}
