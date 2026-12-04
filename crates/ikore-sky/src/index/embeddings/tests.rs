use super::*;
use crate::coordinates::CoordinateSpec;
use crate::observatory::{ConstellationId, ConstellationType, StarId, StarKind, StarRevisionBase};

const MARKDOWN: &str = concat!(
    "---\r\n",
    "type: decision\r\n",
    "id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A\r\n",
    "title: Hidden frontmatter title\r\n",
    "---\r\n",
    "# Hidden H1\r\n",
    "## Purpose\r\n",
    "Settle   orders. [operator:: excluded-field] [[excluded-wikilink]]\r\n",
    "field:: excluded-metadata\r\n",
    "## Context\r\n",
    "Before `code-in-a\r\n",
    "code-in-b `after.\r\n",
    "~~~rs\r\n",
    "excluded_fenced_code();\r\n",
    "~~~~\r\n",
    "    excluded_indented_code();\r\n",
    "contracts:: [[excluded-destination]]\r\n",
    "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · decision\r\n",
    "> Explain the rule. `excluded_inline_code()`\r\n",
    "> coordinates: `src/hidden.rs `· fp: `hidden_source_line()`\r\n",
    "> also: `src/hidden_secondary.rs `· fp: `hidden_secondary_line()`\r\n",
    "> affects:: [[excluded-star-line]]\r\n",
    "### Exceptions\r\n",
    "Apply the exchange rate.\r\n",
    "## Consequences\r\n",
    "Round for display only.\r\n",
    "## Human notes\r\n",
    "Excluded private human notes.\r\n",
);

#[test]
fn markdown_projection_excludes_metadata_and_keeps_sections_in_document_order() {
    let pin = pinned_embedding_model();
    let projection =
        build_constellation_embedding_input_from_markdown(MARKDOWN, "ledger", &pin, "v3")
            .expect("valid markdown projection")
            .expect("nonempty visible text");
    assert_eq!(
        projection.normalized_text,
        concat!(
            "Purpose\n",
            "Settle orders.\n",
            "Context\n",
            "Before after.\n",
            "Explain the rule.\n",
            "Exceptions\n",
            "Apply the exchange rate.\n",
            "Consequences\n",
            "Round for display only.",
        )
    );
    let identity = format!(
        "ledger\0{}\0{}\0v3\0search_document: {}",
        pin.tag, pin.manifest_sha256, projection.normalized_text,
    );
    assert_eq!(
        projection.cache_key_sha256,
        lower_hex(&Sha256::digest(identity))
    );
}

fn example_star(heading: &str, text: &str) -> Star {
    Star {
        id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()),
        constellation_id: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()),
        heading: heading.to_owned(),
        kind: StarKind::Decision,
        text: text.to_owned(),
        primary_coordinate: None,
        also: Vec::new(),
        lines: Vec::new(),
        base: StarRevisionBase("1".repeat(64)),
    }
}

#[test]
fn parsed_projection_groups_stars_but_star_uses_immediate_heading() {
    let pin = pinned_embedding_model();
    let star = example_star("Source title\0Context\0Rounding", "Pay only once.");
    let projection = build_star_embedding_input("Source title", &star, "ledger", &pin, "v3")
        .expect("star projection");
    assert_eq!(
        projection.normalized_text,
        "Source title\nRounding\nPay only once."
    );

    let constellation = Constellation {
        id: star.constellation_id.clone(),
        relative_path: "billing.md".to_owned(),
        constellation_type: ConstellationType::Decision,
        title: "Source title".to_owned(),
        region: None,
        headings: vec!["Context".to_owned(), "Decision".to_owned()],
        stars: vec![
            example_star("Source title\0Decision", "Store integer cents."),
            star,
        ],
        lines: Vec::new(),
        human_notes: Some("Private notes.".to_owned()),
    };
    let projection = build_constellation_embedding_input(&constellation, "ledger", &pin, "v3")
        .expect("constellation projection")
        .expect("nonempty visible text");
    assert_eq!(
        projection.normalized_text,
        "Context\nRounding\nPay only once.\nDecision\nStore integer cents."
    );
}

#[test]
fn builders_refuse_protected_content_in_projected_fields_and_ignore_the_fingerprint() {
    let pin = pinned_embedding_model();
    let secret = "ghp_syntheticabcdefghijklmnop";
    let markdown = MARKDOWN.replace("excluded_fenced_code();", secret);
    let error = build_constellation_embedding_input_from_markdown(&markdown, "ledger", &pin, "v3")
        .expect_err("protected content must fail closed");
    assert_eq!(error.code, IndexErrorCode::StarSecret);
    assert!(!error.message.contains(secret));

    let mut star = example_star("Context", "Pay only once.");
    star.text = format!("Pay only once with {secret}.");
    let error = build_star_embedding_input("Source title", &star, "ledger", &pin, "v3")
        .expect_err("protected Star text must fail closed");
    assert_eq!(error.code, IndexErrorCode::StarSecret);
    assert!(!error.message.contains(secret));

    // The fingerprint never reaches an embedding (CO-R11), so it is not part of this check.
    let mut star = example_star("Context", "Pay only once.");
    star.primary_coordinate = Some(CoordinateSpec::Concrete {
        path: "src/main.rs".to_owned(),
        symbol: None,
        fp: secret.to_owned(),
    });
    let projection = build_star_embedding_input("Source title", &star, "ledger", &pin, "v3")
        .expect("fingerprint is excluded from the projection");
    assert!(!projection.normalized_text.contains(secret));
}

#[test]
fn chunker_preserves_utf8_and_all_content_under_the_conservative_limit() {
    let pin = pinned_embedding_model();
    let text = format!(
        "{}\nA sentence with a fraction ½ and café. {}",
        "w".repeat(5000),
        "本文".repeat(600),
    );
    let chunks = split_document_chunks(&text, &pin).expect("valid chunks");
    assert!(chunks.len() > 1);
    assert_eq!(chunks.concat(), text);
    for chunk in chunks {
        assert!(!chunk.is_empty());
        let reserved = DOCUMENT_PREFIX.len() + SPECIAL_TOKEN_RESERVE;
        let bound: usize = chunk.chars().map(scalar_units).sum();
        assert!(bound + reserved <= pin.max_context_tokens);
    }

    let mut small_pin = pin;
    small_pin.max_context_tokens = DOCUMENT_PREFIX.len() + SPECIAL_TOKEN_RESERVE + 5;
    assert_eq!(
        split_document_chunks("abc\n defghijk", &small_pin).expect("line boundary"),
        ["abc\n", " defg", "hijk"]
    );
    assert_eq!(
        split_document_chunks("½", &small_pin)
            .expect_err("atomic scalar too large")
            .code,
        IndexErrorCode::ContextLimitExceeded
    );
    small_pin.max_context_tokens = DOCUMENT_PREFIX.len() + SPECIAL_TOKEN_RESERVE;
    assert_eq!(
        split_document_chunks("a", &small_pin)
            .expect_err("no space for content")
            .code,
        IndexErrorCode::ContextLimitExceeded
    );
    assert_eq!(
        bisect_document_chunk("é½").expect("UTF-8 split"),
        ("é", "½")
    );
    assert_eq!(
        bisect_document_chunk("é")
            .expect_err("indivisible scalar")
            .code,
        IndexErrorCode::ContextLimitExceeded
    );
}

#[test]
fn vector_encoding_uses_weighted_unit_vectors_and_rejects_invalid_inputs() {
    let encoded = encode_and_validate_vector(&[(3, vec![9.0, 0.0]), (4, vec![0.0, 2.0])], 2)
        .expect("weighted vector");
    assert_eq!(encoded.dimension, 2);
    assert_eq!(
        encoded.bytes_le,
        [0.6_f32.to_le_bytes(), 0.8_f32.to_le_bytes()].concat()
    );

    for bad in [
        vec![],
        vec![(0, vec![1.0, 0.0])],
        vec![(1, vec![1.0])],
        vec![(1, vec![0.0, 0.0])],
        vec![(1, vec![f32::NAN, 0.0])],
        vec![(1, vec![f32::INFINITY, 0.0])],
        vec![(1, vec![1.0, 0.0]), (1, vec![-1.0, 0.0])],
    ] {
        assert_eq!(
            encode_and_validate_vector(&bad, 2)
                .expect_err("invalid vector")
                .code,
            IndexErrorCode::InvalidVector
        );
    }
}

#[derive(Default)]
struct RecordingProvider {
    fetched: Vec<(Vec<String>, String)>,
    responses: VecDeque<Vec<Vec<f32>>>,
    digest_mismatch: bool,
    digest_checks: usize,
}

impl EmbeddingProvider for RecordingProvider {
    fn embed_batch(
        &mut self,
        inputs: &[String],
        keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError> {
        self.fetched.push((inputs.to_vec(), keep_alive.to_owned()));
        Ok(self
            .responses
            .pop_front()
            .unwrap_or_else(|| vec![vec![1.0, 0.0]; inputs.len()]))
    }

    fn check_model_digest(&mut self) -> Result<String, IndexError> {
        self.digest_checks += 1;
        Ok(if self.digest_mismatch {
            "different digest".to_owned()
        } else {
            pinned_embedding_model().manifest_sha256
        })
    }
}

#[test]
fn scheduler_evicts_least_recent_query_and_honors_background_limit() {
    let mut provider = RecordingProvider::default();
    let jobs = [
        ScheduledEmbeddingJob {
            lane: EmbeddingQueueLane::Background,
            inputs: (0..18)
                .map(|index| format!("search_document: note {index}"))
                .collect(),
        },
        ScheduledEmbeddingJob {
            lane: EmbeddingQueueLane::Interactive,
            inputs: ["a", "b", "a", "c", "a", "b"]
                .map(build_query_embedding_input)
                .to_vec(),
        },
    ];
    let report = run_embedding_scheduler(&jobs, 2, 1, &mut provider).expect("queue runs");
    let queries: Vec<_> = provider.fetched[..4]
        .iter()
        .map(|(batch, _)| batch[0].as_str())
        .collect();
    assert_eq!(
        queries,
        [
            "search_query: a",
            "search_query: b",
            "search_query: c",
            "search_query: b"
        ]
    );
    assert_eq!(report.query_cache_hits, 2);

    let mut provider = RecordingProvider::default();
    let report = run_embedding_scheduler(&jobs, 0, 32, &mut provider).expect("queue runs");
    assert_eq!(report.batches_dispatched, 3);
    assert_eq!(report.query_cache_hits, 0);
    assert_eq!(report.max_background_batch_size, 16);
    assert_eq!(report.digest_checks_performed, provider.digest_checks);
    assert_eq!(provider.digest_checks, 1);
    assert_eq!(
        provider
            .fetched
            .iter()
            .map(|(batch, _)| batch.len())
            .collect::<Vec<_>>(),
        [6, 16, 2]
    );
    assert!(
        provider
            .fetched
            .iter()
            .all(|(_, keep_alive)| keep_alive == "30m")
    );
}

#[test]
fn scheduler_rejects_mismatched_digest_or_batch_vectors() {
    let jobs = [ScheduledEmbeddingJob {
        lane: EmbeddingQueueLane::Interactive,
        inputs: ["a", "b"].map(build_query_embedding_input).to_vec(),
    }];
    let mut wrong_digest = RecordingProvider {
        digest_mismatch: true,
        ..Default::default()
    };
    let error =
        run_embedding_scheduler(&jobs, 2, 2, &mut wrong_digest).expect_err("digest mismatch");
    assert_eq!(error.code, IndexErrorCode::ModelDigestMismatch);
    assert_eq!(wrong_digest.digest_checks, 1);
    assert!(wrong_digest.fetched.is_empty());

    for responses in [
        VecDeque::from([vec![]]),
        VecDeque::from([vec![vec![1.0, 0.0]], vec![vec![1.0]]]),
        VecDeque::from([vec![vec![0.0, 0.0]]]),
        VecDeque::from([vec![vec![f32::NAN, 1.0]]]),
    ] {
        let mut provider = RecordingProvider {
            responses,
            ..Default::default()
        };
        let error = run_embedding_scheduler(&jobs, 2, 1, &mut provider).expect_err("invalid batch");
        assert_eq!(error.code, IndexErrorCode::InvalidVector);
    }
}
