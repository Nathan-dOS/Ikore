use super::metrics::RetrievalSystem;
use super::*;
use std::{collections::BTreeMap, fs};
use tempfile::tempdir;
mod diversity;

#[test]
fn frozen_corpus_survives_both_encodings_and_the_real_vault_parser() {
    let corpus = Corpus::load().unwrap();
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    vault::materialize_with_history(a.path(), false).unwrap();
    corpus.render(a.path()).unwrap();
    corpus.render(b.path()).unwrap();
    corpus.validate(a.path()).unwrap();
    assert_eq!(
        tree_hashes(&a.path().join("observatory")).unwrap(),
        tree_hashes(&b.path().join("observatory")).unwrap()
    );
    let mut categories = BTreeMap::new();
    for q in &corpus.questions {
        *categories.entry(&q.category).or_insert(0) += 1;
    }
    assert_eq!(categories.len(), 7);
    assert!(categories.values().all(|n| *n >= 8));
    assert!(
        fs::read_to_string(a.path().join("Cargo.toml"))
            .unwrap()
            .contains("[package]")
    );
}

#[test]
fn metrics_handle_unanswered_questions_and_duplicate_evidence() {
    metrics::check_examples();
    assert_eq!(
        vault::sentence_count(
            "Use a carrier, e.g. Atlas. Check its ID, i.e. the ledger ID. Save changes!"
        ),
        3
    );
    assert_eq!(vault::sentence_count("At the end, e.g."), 1);
    assert_eq!(vault::sentence_count("Wait... Really?!"), 2);
}

#[test]
fn reference_labels_resolve_and_scale_respects_the_requested_density() {
    let corpus = Corpus::load().unwrap();
    let catalog: BTreeMap<_, _> = corpus.facts.iter().map(|f| (f.id.as_str(), f)).collect();
    assert!((250..=400).contains(&catalog.len()));
    let mut types = BTreeMap::new();
    for f in &corpus.facts {
        for r in &f.relations {
            assert!(catalog.contains_key(r.target.as_str()));
            *types.entry(r.r#type.as_str()).or_insert(0usize) += 1;
        }
        if let Some(c) = &f.code {
            assert!(c.lines[0] > 0 && c.lines[0] <= c.lines[1]);
            assert!(
                std::path::Path::new(&c.path)
                    .components()
                    .all(|p| matches!(p, std::path::Component::Normal(_)))
            );
            let name = c.path.rsplit('/').next().unwrap().to_ascii_lowercase();
            assert!(
                !name.starts_with(".env")
                    && !name.starts_with("secrets.")
                    && !name.ends_with(".pem")
                    && !name.ends_with(".key")
            );
            assert!(
                c.fp.split(|ch: char| !ch.is_alphanumeric() && ch != '_')
                    .any(|word| word.len() >= 3
                        && word.starts_with(|ch: char| ch.is_alphabetic() || ch == '_'))
            );
        }
    }
    for ty in [
        "contracts",
        "tested-by",
        "affects",
        "link",
        "implements",
        "depends-on",
        "configures",
        "reads",
        "writes",
        "emits",
        "consumes",
        "exposes",
        "decided-by",
        "supersedes",
        "part-of",
        "risks",
    ] {
        assert!(types[ty] >= 8);
    }
    for q in &corpus.questions {
        if let Some(loc) = &q.expected_location {
            assert!(q.required_facts.iter().any(|id| {
                catalog[id.as_str()]
                    .code
                    .as_ref()
                    .is_some_and(|c| c.path == loc.path && c.lines.contains(&loc.line))
            }));
        }
        for edge in &q.chain {
            assert!(
                catalog[edge["source"].as_str().unwrap()]
                    .relations
                    .iter()
                    .any(|r| r.r#type == edge["type"] && r.target == edge["target"])
            );
        }
    }
    let configs: Vec<scale::Scale> = data("scale.yaml").unwrap();
    let sample = configs[0].generate().unwrap();
    assert_eq!(
        sample
            .facts
            .iter()
            .map(|f| f.relations.len())
            .sum::<usize>(),
        configs[0].edges
    );
    let large = &configs[2];
    assert!(
        (0..large.notes)
            .map(|n| large.stars_per_note[n % large.stars_per_note.len()])
            .sum::<usize>()
            > 50000
    );
    let mutations: Vec<scale::Mutation> = data("mutations.yaml").unwrap();
    for case in mutations {
        assert_eq!(case.star, vault::id("star", &case.fact));
    }
    assert!(matches!(
        metrics::Sky::default()
            .retrieve(&corpus.questions[0], metrics::Mode::Native)
            .unwrap_err()
            .downcast_ref::<metrics::Unimplemented>(),
        Some(metrics::Unimplemented("4d"))
    ));
}

#[test]
fn paired_corpus_rules_normalize_synthetic_rust_ts_nearest_fp_and_exclusions() {
    let root = tempdir().unwrap();
    // 1) Rust integration test file (bare symbol -> Stage-1 crate::tests::... qualifier).
    vault::write(
        root.path(),
        "tests/sample_rules.rs",
        "#[test]\nfn checks_ceiling_limit() {\n    let ceiling_value = 42;\n    assert_eq!(ceiling_value, 42);\n}\n",
    )
    .unwrap();
    // 2) TypeScript file (symbol without param types -> Stage-1 signature).
    vault::write(
        root.path(),
        "ui/calc.ts",
        "export function sumWeight(leftGrams: number, rightGrams: number): number {\n    return leftGrams + rightGrams;\n}\n",
    )
    .unwrap();
    // 3) Python file where line 4 fails F4 (>16 char string literal), and both line 3 and line 5
    //    are equally close (distance 1) and pass F1-F5: tie must go to smaller line (line 3)!
    vault::write(
        root.path(),
        "src/tie.py",
        "def inspect_order(order_count):\n    min_batch = 10\n    first_valid_anchor = order_count + min_batch\n    bad_msg = \"this literal exceeds sixteen characters\"\n    second_valid_anchor = order_count * min_batch\n    return first_valid_anchor + second_valid_anchor\n",
    )
    .unwrap();
    // 4) Unrepairable file where every line violates F4: must be excluded with its question.
    vault::write(
        root.path(),
        "src/only_long.py",
        "ONLY_SECRET_LINE = \"a literal that definitely exceeds sixteen chars\"\n",
    )
    .unwrap();

    let note = |path: &str, ty: &str, heading: &str| Note {
        path: path.to_owned(),
        r#type: ty.to_owned(),
        heading: heading.to_owned(),
    };
    let corpus = Corpus {
        facts: vec![
            Fact {
                id: "SYN1".to_owned(),
                text: "The ceiling limit test checks the fixed forty-two ceiling.".to_owned(),
                kind: "test".to_owned(),
                feature: "sample".to_owned(),
                constellation: note("tests/sample-tests.md", "test-suite", "Tests"),
                code: Some(Code {
                    path: "tests/sample_rules.rs".to_owned(),
                    symbol: Some("checks_ceiling_limit".to_owned()),
                    lines: [2, 2],
                    fp: "fn checks_ceiling_limit() {".to_owned(),
                }),
                relations: Vec::new(),
                confusable_with: Vec::new(),
            },
            Fact {
                id: "SYN2".to_owned(),
                text: "The weight helper sums two parcel weights in grams.".to_owned(),
                kind: "behavior".to_owned(),
                feature: "sample".to_owned(),
                constellation: note("components/sample.md", "component", "Stars"),
                code: Some(Code {
                    path: "ui/calc.ts".to_owned(),
                    symbol: Some("ui/calc.ts#sumWeight".to_owned()),
                    lines: [2, 2],
                    fp: "return leftGrams + rightGrams;".to_owned(),
                }),
                relations: Vec::new(),
                confusable_with: Vec::new(),
            },
            Fact {
                id: "SYN3".to_owned(),
                text: "The inspection helper validates batch order counts.".to_owned(),
                kind: "behavior".to_owned(),
                feature: "sample".to_owned(),
                constellation: note("components/sample.md", "component", "Stars"),
                code: Some(Code {
                    path: "src/tie.py".to_owned(),
                    symbol: Some("tie.inspect_order".to_owned()),
                    lines: [4, 4],
                    fp: "bad_msg =".to_owned(),
                }),
                relations: Vec::new(),
                confusable_with: Vec::new(),
            },
            Fact {
                id: "SYN4".to_owned(),
                text: "The unrepairable line always holds a long literal.".to_owned(),
                kind: "behavior".to_owned(),
                feature: "sample".to_owned(),
                constellation: note("components/sample.md", "component", "Stars"),
                code: Some(Code {
                    path: "src/only_long.py".to_owned(),
                    symbol: None,
                    lines: [1, 1],
                    fp: "ONLY_SECRET_LINE".to_owned(),
                }),
                relations: Vec::new(),
                confusable_with: Vec::new(),
            },
        ],
        questions: vec![
            Question {
                id: "QS1".to_owned(),
                text: "How does the helper sum weights?".to_owned(),
                required_facts: vec!["SYN2".to_owned()],
                expected_location: None,
                feature: "sample".to_owned(),
                stage: "Implement".to_owned(),
                category: "lookup".to_owned(),
                chain: Vec::new(),
                names_feature: false,
            },
            Question {
                id: "QS2".to_owned(),
                text: "What does the unrepairable file contain?".to_owned(),
                required_facts: vec!["SYN4".to_owned()],
                expected_location: None,
                feature: "sample".to_owned(),
                stage: "Implement".to_owned(),
                category: "lookup".to_owned(),
                chain: Vec::new(),
                names_feature: false,
            },
        ],
    };

    let paired = corpus.prepare_paired(root.path()).unwrap();
    assert_eq!(paired.total_facts, 4);
    assert_eq!(paired.corpus.facts.len(), 3);
    assert_eq!(paired.excluded_facts, vec!["SYN4"]);
    assert_eq!(paired.excluded_questions, vec!["QS2"]);
    assert_eq!(paired.corpus.questions.len(), 1);
    assert_eq!(paired.corpus.questions[0].id, "QS1");

    let syn1 = paired
        .corpus
        .facts
        .iter()
        .find(|f| f.id == "SYN1")
        .unwrap()
        .code
        .as_ref()
        .unwrap();
    assert_eq!(
        syn1.symbol.as_deref(),
        Some("crate::tests::sample_rules::checks_ceiling_limit")
    );
    let syn2 = paired
        .corpus
        .facts
        .iter()
        .find(|f| f.id == "SYN2")
        .unwrap()
        .code
        .as_ref()
        .unwrap();
    assert_eq!(
        syn2.symbol.as_deref(),
        Some("ui/calc.ts#sumWeight(number, number)")
    );
    let syn3 = paired
        .corpus
        .facts
        .iter()
        .find(|f| f.id == "SYN3")
        .unwrap()
        .code
        .as_ref()
        .unwrap();
    assert_eq!(
        syn3.lines,
        [3, 3],
        "tie between line 3 and line 5 must choose the smaller line"
    );

    // Paired Observatory renders and validates cleanly, and diagnosis never leaks any fp text.
    paired.corpus.render(root.path()).unwrap();
    paired.corpus.validate(root.path()).unwrap();
    let idx_dir = tempdir().unwrap();
    let mut handle = ikore_sky::index::open_sky_index(idx_dir.path(), "paired-syn").unwrap();
    let generation =
        ikore_sky::index::rebuild_index(&mut handle, root.path(), "main", "paired-head").unwrap();
    let rows = ikore_sky::index::read_generation_rows(&handle, &generation).unwrap();
    assert_eq!(rows.stars.len(), 3);
    assert!(
        rows.stars
            .iter()
            .all(|star| star.state == ikore_sky::coordinates::StarState::Verified),
        "every kept synthetic Star must index as Verified"
    );
    let diag_str = paired.diagnosis_value("synthetic").to_string();
    for secret in [
        "fn checks_ceiling_limit",
        "return leftGrams",
        "bad_msg",
        "first_valid_anchor",
        "ONLY_SECRET_LINE",
        "exceeds sixteen",
    ] {
        assert!(
            !diag_str.contains(secret),
            "diagnosis JSON must not leak fp/source text: {secret}"
        );
    }
}

#[test]
fn paired_frozen_corpus_resolves_all_298_facts_with_zero_exclusions_and_sanitized_diagnosis() {
    let manifest_sha = manifest().unwrap();
    let corpus = Corpus::load().unwrap();
    let root = tempdir().unwrap();
    vault::materialize_with_history(root.path(), false).unwrap();

    let paired = corpus.prepare_paired(root.path()).unwrap();
    assert_eq!(paired.total_facts, 298);
    assert_eq!(paired.already_valid_facts, 235);
    assert_eq!(paired.corpus.facts.len(), 298);
    assert!(paired.excluded_facts.is_empty());
    assert!(paired.excluded_questions.is_empty());
    assert_eq!(paired.diagnosis.len(), 63);
    assert!(paired.diagnosis.iter().all(|d| d.verified_after));

    let f0162 = paired
        .diagnosis
        .iter()
        .find(|d| d.fact_id == "F0162")
        .expect("F0162 diagnosis");
    assert_eq!(f0162.cause, "(ii)");
    assert_eq!(f0162.rule, "nearest_valid_line_fp");
    assert_eq!(f0162.before.line, Some(38));
    assert_eq!(f0162.after.line, Some(39));

    let cause_i_count = paired.diagnosis.iter().filter(|d| d.cause == "(i)").count();
    let cause_ii_count = paired
        .diagnosis
        .iter()
        .filter(|d| d.cause == "(ii)")
        .count();
    let cause_iii_count = paired
        .diagnosis
        .iter()
        .filter(|d| d.cause == "(iii)")
        .count();
    assert_eq!(cause_i_count, 62);
    assert_eq!(cause_ii_count, 1);
    assert_eq!(cause_iii_count, 0);

    paired.corpus.render(root.path()).unwrap();
    paired.corpus.validate(root.path()).unwrap();

    // Rebuilding the real Sky index over the paired Observatory verifies all 298 Stars (0 stale/quarantined).
    let idx_dir = tempdir().unwrap();
    let mut handle = ikore_sky::index::open_sky_index(idx_dir.path(), "paired-test").unwrap();
    let generation =
        ikore_sky::index::rebuild_index(&mut handle, root.path(), "main", "paired-head").unwrap();
    let rows = ikore_sky::index::read_generation_rows(&handle, &generation).unwrap();
    assert_eq!(rows.stars.len(), 298);
    assert!(
        rows.stars
            .iter()
            .all(|star| star.state == ikore_sky::coordinates::StarState::Verified),
        "every Star in the paired frozen corpus must index as Verified"
    );

    // Verify zero `fp` strings from the frozen or paired corpus leak into the diagnosis JSON.
    let diag_str = paired.diagnosis_value(&manifest_sha).to_string();
    for fact in corpus.facts.iter().chain(&paired.corpus.facts) {
        if let Some(code) = &fact.code {
            assert!(
                !diag_str.contains(&code.fp),
                "diagnosis JSON leaked fp of {}",
                fact.id
            );
        }
    }
    assert_eq!(manifest().unwrap(), manifest_sha);
}
