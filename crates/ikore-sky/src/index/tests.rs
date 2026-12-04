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
