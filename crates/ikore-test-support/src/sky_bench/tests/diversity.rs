use super::*;
use std::collections::BTreeSet;

const FEATURES: [&str; 12] = [
    "intake",
    "weighing",
    "sorting",
    "packing",
    "dispatch",
    "tracking",
    "customs",
    "delivery",
    "returns",
    "claims",
    "billing",
    "remittance",
];

// Exclude delimiters, comments and literal rows, even in short tables.
// Compare both unique lines and their multiplicities against the smaller file.
fn substantive(line: &str) -> bool {
    let line = line.trim();
    if ["//", "/*", "\"\"\""].iter().any(|s| line.starts_with(s)) {
        return false;
    }
    if line.starts_with('#')
        && !line.starts_with("#[")
        && !line.starts_with("#include")
        && !line.starts_with("#define")
    {
        return false;
    }
    let mut quote = None;
    let mut escaped = false;
    let mut code = String::new();
    for ch in line.chars() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else {
            code.push(ch);
        }
    }
    code.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| {
            word.starts_with(|ch: char| ch.is_alphabetic())
                && !matches!(word, "true" | "false" | "True" | "False" | "None" | "null")
        })
}

// Named fields inside multiline literal tables can look like code one row at
// a time. Exclude the entire run once it exceeds the small-case allowance.
fn literal_row(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = bytes[i];
        i += 1;
        if ch == b'"' || ch == b'\'' {
            while i < bytes.len() {
                let current = bytes[i];
                i += 1;
                if current == b'\\' {
                    i = (i + 1).min(bytes.len());
                } else if current == ch {
                    break;
                }
            }
        } else if ch.is_ascii_alphabetic() || ch == b'_' {
            let start = i - 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if !matches!(
                &line[start..i],
                "true" | "false" | "True" | "False" | "None" | "null"
            ) && !line[i..].trim_start().starts_with([':', '{'])
            {
                return false;
            }
        } else if !ch.is_ascii_whitespace()
            && !ch.is_ascii_digit()
            && !b"[]{}():,.+-;".contains(&ch)
        {
            return false;
        }
    }
    true
}

fn source_lines(source: &str) -> Vec<&str> {
    let lines: Vec<_> = source.lines().map(str::trim).collect();
    lines
        .chunk_by(|a, b| literal_row(a) == literal_row(b))
        .filter(|run| run.len() <= 30 || !literal_row(run[0]))
        .flatten()
        .copied()
        .filter(|line| substantive(line))
        .collect()
}

#[test]
fn mock_has_substantive_code_and_distinct_feature_files() {
    let root = fixtures().join("mock-repo");
    let mut files = Vec::new();
    let mut total = 0;
    for path in vault::files(&root).unwrap() {
        let name = path.to_string_lossy().to_ascii_lowercase();
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if !matches!(ext, "rs" | "js" | "ts" | "tsx" | "py" | "c" | "h" | "cs") {
            continue;
        }
        let source = fs::read_to_string(root.join(&path)).unwrap();
        let lines = source_lines(&source);
        total += lines.len();
        if let Some(feature) = FEATURES.iter().find(|f| name.contains(**f)) {
            let mut normalized = BTreeMap::<String, usize>::new();
            for line in lines {
                *normalized
                    .entry(line.to_ascii_lowercase().replace(feature, "<feature>"))
                    .or_default() += 1;
            }
            if !normalized.is_empty() {
                files.push((name, feature, normalized));
            }
        }
    }
    assert!(total >= 7000, "only {total} substantive lines");
    for (i, (a, feature, x)) in files.iter().enumerate() {
        for (b, other, y) in &files[i + 1..] {
            if feature == other {
                continue;
            }
            let common = x.keys().filter(|line| y.contains_key(*line)).count();
            let weighted: usize = x
                .iter()
                .map(|(line, n)| n.min(y.get(line).unwrap_or(&0)))
                .sum();
            assert!(
                weighted * 100 <= 40 * x.values().sum::<usize>().min(y.values().sum()),
                "{a} and {b} share too many repeated lines"
            );
            let shortest = x.len().min(y.len());
            assert!(
                common * 100 <= shortest * 40,
                "{a} and {b} share {common}/{shortest} normalized lines"
            );
        }
    }
}

// Collapse domain vocabulary, including identifiers and numbers, but retain
// grammatical words so that changing just the parcel nouns cannot hide a clone.
fn skeleton(text: &str) -> String {
    const GRAMMAR: &str = "a an the what when where how why which who whose can could must should would will is are was were has have had does do did and but or so if after before at in from with to as without by for of on than that this these those it its their into out no not still only both each many much long far big often first next";
    metrics::tokens(text)
        .into_iter()
        .map(|token| {
            if GRAMMAR.split_whitespace().any(|term| term == token) {
                token
            } else {
                "_".to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn reference_disambiguates_similar_facts_and_question_forms() {
    let corpus = Corpus::load().unwrap();
    let catalog: BTreeMap<_, _> = corpus.facts.iter().map(|f| (&f.id, f)).collect();
    let mut lengths = Vec::new();
    let mut multiple = 0;
    let mut pairs = BTreeSet::new();
    for f in &corpus.facts {
        lengths.push(f.text.chars().count());
        multiple += usize::from(vault::sentence_count(&f.text) > 1);
        for id in &f.confusable_with {
            let other = catalog[id];
            assert_ne!(f.feature, other.feature);
            pairs.insert((std::cmp::min(&f.id, id), std::cmp::max(&f.id, id)));
        }
    }
    lengths.sort_unstable();
    let n = lengths.len();
    assert!((140..=260).contains(&lengths[n / 2]));
    assert!(multiple * 100 >= 35 * n && lengths.iter().filter(|x| **x > 300).count() * 10 >= n);
    assert!(pairs.len() >= 20);
    let mut shapes = BTreeMap::new();
    let (mut answered, mut blind, mut across, mut low) = (0, 0, 0, 0);
    for q in &corpus.questions {
        *shapes.entry(skeleton(&q.text)).or_insert(0) += 1;
        if let Some(first) = q.required_facts.first() {
            answered += 1;
            assert_eq!(catalog[first].feature, q.feature);
            if !q.names_feature {
                assert!(!q.text.to_lowercase().contains(&q.feature));
                blind += 1;
            }
            across += usize::from(
                q.required_facts
                    .iter()
                    .any(|f| catalog[f].feature != q.feature),
            );
        }
        low += usize::from(
            metrics::overlap(q, &corpus.facts)
                .unwrap()
                .is_some_and(|v| v < 0.2),
        );
    }
    assert!(blind * 4 >= answered && across >= 8 && low * 100 >= 30 * corpus.questions.len());
    assert!(shapes.values().all(|n| *n <= 2), "{shapes:?}");
}

#[test]
fn literal_rows_and_renamed_question_templates_are_detected() {
    let table = (0..40)
        .map(|n| format!("Case {{ grams: {n}, good: true }},"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(source_lines(&table).is_empty());
    for row in [
        "(12, true, 4),",
        "{\"fee\": 325},",
        "   [1, 2, 3],",
        " // a comment",
    ] {
        assert!(!substantive(row));
    }
    assert!(substantive("return balance.checked_sub(debit);"));
    assert_eq!(
        skeleton("How many bags fit in the van?"),
        skeleton("How many crates fit in the lift?")
    );
}
