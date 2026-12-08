use super::{Corpus, Fact, Question, Result, fixtures, hash};
use ikore_sky::coordinates::{
    CoordinateErrorCode, CoordinateSpec, CoordinateState, CoordinatesEventSink,
    default_coordinates_config, extract_symbols, resolve_coordinate, validate_coordinate_f1_f5,
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use walkdir::WalkDir;

pub fn files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in WalkDir::new(root) {
        let e = entry?;
        if e.file_type().is_file() {
            files.push(e.path().strip_prefix(root)?.to_owned());
        }
    }
    files.sort();
    Ok(files)
}
pub fn tree_hashes(root: &Path) -> Result<BTreeMap<String, String>> {
    files(root)?
        .into_iter()
        .map(|p| {
            Ok((
                p.to_string_lossy().replace('\\', "/"),
                hash(&fs::read(root.join(p))?),
            ))
        })
        .collect()
}
pub(super) fn write(root: &Path, path: &str, body: &str) -> Result<()> {
    let p = root.join(path);
    fs::create_dir_all(p.parent().ok_or("missing parent directory")?)?;
    Ok(fs::write(p, body)?)
}
fn git(root: &Path, args: &[&str], sequence: usize) -> Result<()> {
    let date = format!("{} +0000", 1700000000 + sequence * 3600);
    let result = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "core.autocrlf=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=NUL",
        ])
        .env("GIT_AUTHOR_NAME", "Parcel Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Parcel Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args(args)
        .output()?;
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).into_owned().into());
    }
    Ok(())
}
pub fn materialize(root: &Path) -> Result<()> {
    materialize_with_history(root, true)
}
pub(super) fn materialize_with_history(root: &Path, history: bool) -> Result<()> {
    if fs::read_dir(root)?.next().is_some() {
        return Err("materialization requires an empty directory".into());
    }
    let fixture = fixtures().join("mock-repo");
    if history {
        git(root, &["init", "-q", "-b", "main"], 0)?;
    }
    let mut groups = vec![Vec::new(); 37];
    let lanes = [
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
    for p in files(&fixture)? {
        let name = p.to_string_lossy().replace('\\', "/");
        let dest = name.strip_suffix(".fixture").unwrap_or(&name);
        let body = fs::read_to_string(fixture.join(p))?;
        let key = dest.to_ascii_lowercase();
        let group = lanes
            .iter()
            .position(|l| key.contains(l))
            .map_or(0, |lane| {
                let phase = if key.starts_with("tests/")
                    || key.contains("_test")
                    || key.contains(".test.")
                    || key.contains("checks")
                    || key.contains("test_")
                {
                    2
                } else if key.starts_with("src/") || key.starts_with("config/") {
                    0
                } else {
                    1
                };
                1 + lane * 3 + phase
            });
        groups[group].push((dest.to_string(), body));
    }
    for (i, group) in groups.into_iter().enumerate() {
        for (p, body) in group {
            write(root, &p, &body)?;
        }
        if !history {
            continue;
        }
        git(root, &["add", "--", "."], i)?;
        let message = if i == 0 {
            "Initialize parcel clearinghouse".to_owned()
        } else {
            format!(
                "{}: {}",
                lanes[(i - 1) / 3],
                [
                    "establish operational rules and desk presets",
                    "connect the regional carrier interface",
                    "exercise workflow and operand boundaries"
                ][(i - 1) % 3]
            )
        };
        write(root, ".git/parcel-message", &message)?;
        git(root, &["commit", "-q", "-F", ".git/parcel-message"], i)?;
    }
    Ok(())
}
pub fn id(prefix: &str, key: &str) -> String {
    let bytes = Sha256::digest(format!("parcel-ledger-v1/{key}"));
    let mut n = u128::from_be_bytes(bytes[..16].try_into().unwrap());
    let mut out = [b'0'; 26];
    for ch in out.iter_mut().rev() {
        *ch = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ"[(n & 31) as usize];
        n >>= 5;
    }
    format!("{prefix}_{}", std::str::from_utf8(&out).unwrap())
}
pub fn headings(kind: &str) -> &'static [&'static str] {
    match kind {
        "feature" => &["Purpose", "Behavior", "Stars"],
        "component" => &["Purpose", "Stars"],
        "contract" => &["Scope", "Contract", "Stars"],
        "test-suite" => &["Scope", "Tests"],
        "decision" => &["Context", "Decision", "Consequences"],
        "hub" => &["Purpose", "Map"],
        "glossary" => &["Terms"],
        _ => &[],
    }
}
pub fn note_title(path: &str) -> String {
    path.rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".md")
        .replace('-', " ")
}
fn span(s: &str) -> String {
    let length = s.split(|c| c != '\u{60}').map(str::len).max().unwrap_or(0) + 1;
    let ticks = "\u{60}".repeat(length);
    format!("{ticks}{s}{ticks}")
}
fn allowed_kind(note: &str, kind: &str) -> bool {
    match note {
        "feature" | "component" => matches!(
            kind,
            "behavior"
                | "test"
                | "contract"
                | "invariant"
                | "config"
                | "data-model"
                | "flow"
                | "decision"
                | "gotcha"
        ),
        "contract" => matches!(
            kind,
            "contract" | "invariant" | "data-model" | "test" | "decision" | "gotcha"
        ),
        "test-suite" => matches!(kind, "test" | "behavior" | "invariant" | "gotcha"),
        "decision" => matches!(kind, "decision" | "gotcha"),
        "hub" => matches!(kind, "glossary" | "decision" | "flow" | "gotcha"),
        "glossary" => matches!(kind, "glossary" | "decision"),
        _ => false,
    }
}
pub(super) fn sentence_count(text: &str) -> usize {
    let mut words = text.split_whitespace().peekable();
    let mut count = 0;
    while let Some(word) = words.next() {
        if word.ends_with(['.', '?', '!'])
            && !(words.peek().is_some()
                && (word.eq_ignore_ascii_case("e.g.") || word.eq_ignore_ascii_case("i.e.")))
        {
            count += 1;
        }
    }
    count
}
impl Corpus {
    pub fn render(&self, root: &Path) -> Result<()> {
        let mut notes: BTreeMap<&str, Vec<&Fact>> = BTreeMap::new();
        let lookup: BTreeMap<_, _> = self
            .facts
            .iter()
            .map(|f| (f.id.as_str(), f.constellation.path.as_str()))
            .collect();
        for fact in &self.facts {
            notes
                .entry(&fact.constellation.path)
                .or_default()
                .push(fact);
        }
        write(root, "observatory/sky.toml", "format_version = 1\n")?;
        for (path, facts) in notes {
            let title = note_title(path);
            let kind = &facts[0].constellation.r#type;
            let cid = id("con", path);
            let mut obs = format!("---\ntype: {kind}\nid: {cid}\ntitle: {title}\n---\n");
            for heading in headings(kind) {
                obs.push_str(&format!("\n## {heading}\n"));
                for f in facts.iter().filter(|f| f.constellation.heading == *heading) {
                    let sid = id("star", &f.id);
                    let mut callout = format!("> [!star] {sid} · {}\n> {}", f.kind, f.text);
                    if let Some(c) = &f.code {
                        let symbol = c
                            .symbol
                            .as_ref()
                            .map(|s| format!(" · symbol: {}", span(s)))
                            .unwrap_or_default();
                        callout.push_str(&format!(
                            "\n> coordinates: {}{symbol} · fp: {}",
                            span(&c.path),
                            span(&c.fp)
                        ));
                    }
                    let mut lines = BTreeSet::new();
                    for rel in &f.relations {
                        let target = lookup
                            .get(rel.target.as_str())
                            .ok_or("unknown relation target")?
                            .trim_end_matches(".md");
                        let ty = match rel.r#type.as_str() {
                            "contracts" | "tested-by" | "affects" => rel.r#type.as_str(),
                            _ => "link",
                        };
                        if lines.insert((ty, target)) {
                            callout.push_str(&format!("\n> {ty}:: [[{target}]]"));
                        }
                    }
                    let base = hash(format!("{callout}\0{cid}\0{heading}").as_bytes());
                    write(
                        root,
                        &format!("observatory/.sky/stars/{sid}.md"),
                        &format!(
                            "live {sid} {cid} {base} agent parcel-{} parcel-{}\n",
                            f.feature, f.feature
                        ),
                    )?;
                    obs.push_str(&format!("\n{callout}\n"));
                }
            }
            write(root, &format!("observatory/{path}"), &obs)?;
        }
        Ok(())
    }
    pub fn validate(&self, root: &Path) -> Result<()> {
        let mut markers = BTreeSet::new();
        let mut seen_notes = BTreeSet::new();
        let obs = root.join("observatory");
        if fs::read_to_string(obs.join("sky.toml"))? != "format_version = 1\n" {
            return Err("invalid Observatory format version".into());
        }
        let mut new_counts: BTreeMap<String, usize> = BTreeMap::new();
        for f in &self.facts {
            if !markers.insert(&f.text) {
                return Err("duplicate fact text".into());
            }
            let path = &f.constellation.path;
            let note = fs::read_to_string(obs.join(path))?;
            if note.matches(&f.text).count() != 1 {
                return Err(f.id.clone().into());
            }
            let sections = headings(&f.constellation.r#type);
            if !allowed_kind(&f.constellation.r#type, &f.kind) {
                return Err("star kind is not allowed in its constellation".into());
            }
            if !sections.contains(&f.constellation.heading.as_str()) {
                return Err("invalid fact heading".into());
            }
            if seen_notes.insert(path) {
                for line in note.lines().filter_map(|line| line.strip_prefix("> ")) {
                    *new_counts.entry(line.to_owned()).or_default() += 1;
                }
                let yaml = note
                    .strip_prefix("---\n")
                    .and_then(|s| s.split_once("\n---\n"))
                    .ok_or("missing frontmatter")?
                    .0;
                let meta: serde_json::Value = serde_yaml::from_str(yaml)?;
                if meta["id"] != id("con", path)
                    || meta["type"] != f.constellation.r#type
                    || meta["title"] != note_title(path)
                    || note
                        .lines()
                        .filter_map(|l| l.strip_prefix("## "))
                        .collect::<Vec<_>>()
                        != sections
                {
                    return Err("invalid constellation header".into());
                }
            }
            if !(1..=3).contains(&sentence_count(&f.text)) || f.text.chars().count() > 400 {
                return Err("invalid prose".into());
            }
            let sid = id("star", &f.id);
            let cid = id("con", path);
            let header = format!("> [!star] {sid} · {}\n> {}", f.kind, f.text);
            let (before, rest) = note.split_once(&header).ok_or("missing callout")?;
            if before
                .lines()
                .rev()
                .find_map(|line| line.strip_prefix("## "))
                != Some(&f.constellation.heading)
            {
                return Err("callout is outside its assigned heading".into());
            }
            let callout = format!(
                "{header}{}",
                rest.split_once("\n\n").map_or(rest.trim_end(), |(s, _)| s)
            );
            let present = callout
                .lines()
                .filter(|s| s.starts_with("> coordinates: "))
                .count();
            if present != usize::from(f.code.is_some())
                || (f.kind != "gotcha"
                    && f.code.is_none() != matches!(f.kind.as_str(), "decision" | "glossary"))
            {
                return Err("invalid coordinate cardinality".into());
            }
            let base = hash(format!("{callout}\0{cid}\0{}", f.constellation.heading).as_bytes());
            if fs::read_to_string(obs.join(format!(".sky/stars/{sid}.md")))?
                != format!(
                    "live {sid} {cid} {base} agent parcel-{} parcel-{}\n",
                    f.feature, f.feature
                )
            {
                return Err("invalid provenance".into());
            }
            for link in callout.lines().filter_map(|l| {
                l.split_once(":: [[")
                    .and_then(|(_, t)| t.strip_suffix("]]"))
            }) {
                if !obs.join(format!("{link}.md")).is_file() {
                    return Err("broken Line".into());
                }
            }
            if let Some(c) = &f.code {
                let body = fs::read_to_string(root.join(&c.path))?;
                if body.matches(&c.fp).count() != 1
                    || !body
                        .lines()
                        .nth(c.lines[0] - 1)
                        .is_some_and(|l| l.contains(&c.fp))
                    || !(8..=120).contains(&c.fp.chars().count())
                {
                    return Err(format!("invalid fingerprint on {}", f.id).into());
                }
            }
        }
        for f in &self.facts {
            if new_counts.get(&f.text) != Some(&1) {
                return Err(format!("fact occurs outside its assigned note: {}", f.id).into());
            }
        }
        if files(&obs.join(".sky/stars"))?.len() != self.facts.len() {
            return Err("orphan star metadata".into());
        }
        Ok(())
    }

    /// Applies the Layer 5 paired-corpus normalization rules (`5-Q1`) in memory without modifying
    /// any file under `fixtures/sky-bench/`.
    ///
    /// Rules are applied strictly in order:
    /// - `(i)` `stage1_locator_normalization`: converts corpus symbols that omit Stage-1 Rust
    ///   module qualifiers or TypeScript parameter-type lists into the contract Stage-1 locator
    ///   whenever Sky resolves the same line cleanly and strict `F1`–`F5` passes.
    /// - `(ii)` `nearest_valid_line_fp`: on legitimate `F4` (`fp_secret`) refusals, picks the
    ///   nearest source line in the same symbol scope (or file when `symbol` is `None`) that
    ///   passes strict `F1`–`F5`, breaking ties toward the smaller line number.
    /// - Facts that remain unindexable are excluded along with questions requiring them.
    pub fn prepare_paired(&self, root: &Path) -> Result<PairedCorpus> {
        struct NullSink;
        impl CoordinatesEventSink for NullSink {
            fn emit_user_alert(&mut self, _: &str) {}
            fn emit_star_quarantined(&mut self, _: &ikore_sky::observatory::StarId, _: &str) {}
        }

        let cfg = default_coordinates_config();
        let mut already_valid_facts = 0usize;
        let mut diagnosis = Vec::new();
        let mut paired_facts = Vec::with_capacity(self.facts.len());
        let mut excluded_facts = Vec::new();
        let mut excluded_set = BTreeSet::new();

        for fact in &self.facts {
            let Some(code) = &fact.code else {
                already_valid_facts += 1;
                paired_facts.push(fact.clone());
                continue;
            };
            let spec = CoordinateSpec::Concrete {
                path: code.path.clone(),
                symbol: code.symbol.clone(),
                fp: code.fp.clone(),
            };
            let Err(err) = validate_coordinate_f1_f5(root, &spec, &cfg) else {
                already_valid_facts += 1;
                paired_facts.push(fact.clone());
                continue;
            };
            let raw_error = serde_json::to_value(err.code)?
                .as_str()
                .unwrap_or("unknown")
                .to_owned();
            let orig_line = code.lines[0];

            // Rule (i): corpus notation outside Stage-1 locator form.
            if err.code == CoordinateErrorCode::SymbolNotFound
                && let Some(declared) = code.symbol.as_deref()
                && let Ok(resolved) = resolve_coordinate(root, &spec, &cfg)
                && resolved.state == CoordinateState::Verified
                && resolved.line == Some(orig_line as u32)
                && let Some(stage1) = resolved.resolved_symbol
            {
                let rust_unqualified = code.path.ends_with(".rs")
                    && !declared.contains("::")
                    && stage1.ends_with(&format!("::{declared}"));
                let ts_missing_signature = (code.path.ends_with(".ts")
                    || code.path.ends_with(".tsx"))
                    && !declared.contains('(')
                    && stage1.starts_with(&format!("{declared}("));

                if rust_unqualified || ts_missing_signature {
                    let candidate = CoordinateSpec::Concrete {
                        path: code.path.clone(),
                        symbol: Some(stage1.clone()),
                        fp: code.fp.clone(),
                    };
                    if validate_coordinate_f1_f5(root, &candidate, &cfg).is_ok() {
                        let detail = if rust_unqualified {
                            "Rust test function symbol in frozen corpus omits the Stage-1 crate:: module qualifier (CO-R02/CO-R04).".to_owned()
                        } else {
                            "TypeScript function symbol in frozen corpus omits the Stage-1 parameter-type signature (CO-R05).".to_owned()
                        };
                        let mut updated = fact.clone();
                        if let Some(updated_code) = &mut updated.code {
                            updated_code.symbol = Some(stage1.clone());
                        }
                        paired_facts.push(updated);
                        diagnosis.push(PairedFactDiagnosis {
                            fact_id: fact.id.clone(),
                            kind: fact.kind.clone(),
                            path: code.path.clone(),
                            raw_error,
                            cause: "(i)",
                            rule: "stage1_locator_normalization",
                            detail,
                            before: CoordinateStateBeforeAfter {
                                symbol: code.symbol.clone(),
                                line: Some(orig_line),
                            },
                            after: CoordinateStateBeforeAfter {
                                symbol: Some(stage1),
                                line: Some(orig_line),
                            },
                            verified_after: true,
                        });
                        continue;
                    }
                }
            }

            // Rule (ii): legitimate Sky F4 refusal -> nearest valid line in scope (tie -> smaller line).
            if err.code == CoordinateErrorCode::FpSecret {
                let source = fs::read_to_string(root.join(&code.path))?;
                let lines: Vec<&str> = source.lines().collect();
                let range = if let Some(sym) = code.symbol.as_deref() {
                    let mut sink = NullSink;
                    extract_symbols(root, &code.path, &source, &cfg, &mut sink)
                        .ok()
                        .and_then(|(syms, _)| {
                            let mut matches = syms.into_iter().filter(|s| s.locator == sym);
                            let first = matches.next()?;
                            if matches.next().is_some() {
                                return None;
                            }
                            Some((
                                first.start_line as usize,
                                (first.end_line as usize).min(lines.len()),
                            ))
                        })
                } else if !lines.is_empty() {
                    Some((1usize, lines.len()))
                } else {
                    None
                };

                if let Some((start_line, end_line)) = range
                    && start_line >= 1
                    && start_line <= end_line
                {
                    let mut candidate_lines: Vec<usize> = (start_line..=end_line).collect();
                    candidate_lines.sort_by_key(|&line| (line.abs_diff(orig_line), line));
                    let mut repaired = None;
                    for cand_line in candidate_lines {
                        let cand_fp = lines[cand_line - 1].trim();
                        if cand_fp.is_empty() {
                            continue;
                        }
                        let cand_spec = CoordinateSpec::Concrete {
                            path: code.path.clone(),
                            symbol: code.symbol.clone(),
                            fp: cand_fp.to_owned(),
                        };
                        if let Ok(res) = validate_coordinate_f1_f5(root, &cand_spec, &cfg)
                            && res.line == Some(cand_line as u32)
                        {
                            repaired = Some((cand_line, cand_fp.to_owned()));
                            break;
                        }
                    }
                    if let Some((chosen_line, chosen_fp)) = repaired {
                        let mut updated = fact.clone();
                        if let Some(updated_code) = &mut updated.code {
                            updated_code.fp = chosen_fp;
                            updated_code.lines = [chosen_line, chosen_line];
                        }
                        paired_facts.push(updated);
                        diagnosis.push(PairedFactDiagnosis {
                            fact_id: fact.id.clone(),
                            kind: fact.kind.clone(),
                            path: code.path.clone(),
                            raw_error,
                            cause: "(ii)",
                            rule: "nearest_valid_line_fp",
                            detail: "Legitimate Sky F4 refusal on original source line; selected nearest valid line in scope (tie -> smaller line).".to_owned(),
                            before: CoordinateStateBeforeAfter {
                                symbol: code.symbol.clone(),
                                line: Some(orig_line),
                            },
                            after: CoordinateStateBeforeAfter {
                                symbol: code.symbol.clone(),
                                line: Some(chosen_line),
                            },
                            verified_after: true,
                        });
                        continue;
                    }
                }
            }

            // Fallback: exclude unindexable fact from both systems.
            excluded_set.insert(fact.id.clone());
            excluded_facts.push(fact.id.clone());
            diagnosis.push(PairedFactDiagnosis {
                fact_id: fact.id.clone(),
                kind: fact.kind.clone(),
                path: code.path.clone(),
                raw_error,
                cause: "(ii)",
                rule: "excluded_unindexable",
                detail:
                    "No valid Coordinate exists under F1-F5 rules; excluded from paired corpus."
                        .to_owned(),
                before: CoordinateStateBeforeAfter {
                    symbol: code.symbol.clone(),
                    line: Some(orig_line),
                },
                after: CoordinateStateBeforeAfter {
                    symbol: None,
                    line: None,
                },
                verified_after: false,
            });
        }

        if !excluded_set.is_empty() {
            for fact in &mut paired_facts {
                fact.relations
                    .retain(|rel| !excluded_set.contains(&rel.target));
                fact.confusable_with
                    .retain(|other| !excluded_set.contains(other));
            }
        }

        let mut paired_questions: Vec<Question> = Vec::with_capacity(self.questions.len());
        let mut excluded_questions = Vec::new();
        for question in &self.questions {
            if question
                .required_facts
                .iter()
                .any(|fact_id| excluded_set.contains(fact_id))
            {
                excluded_questions.push(question.id.clone());
            } else {
                paired_questions.push(question.clone());
            }
        }

        Ok(PairedCorpus {
            corpus: Corpus {
                facts: paired_facts,
                questions: paired_questions,
            },
            total_facts: self.facts.len(),
            already_valid_facts,
            diagnosis,
            excluded_facts,
            excluded_questions,
        })
    }
}

/// Sanitized before/after Coordinate summary (never includes fingerprint or source text).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CoordinateStateBeforeAfter {
    pub symbol: Option<String>,
    pub line: Option<usize>,
}

/// Sanitized diagnosis entry for one fact normalized or excluded under `5-Q1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairedFactDiagnosis {
    pub fact_id: String,
    pub kind: String,
    pub path: String,
    pub raw_error: String,
    pub cause: &'static str,
    pub rule: &'static str,
    pub detail: String,
    pub before: CoordinateStateBeforeAfter,
    pub after: CoordinateStateBeforeAfter,
    pub verified_after: bool,
}

/// Result of preparing a paired Observatory corpus under `5-Q1` without modifying frozen fixtures.
pub struct PairedCorpus {
    pub corpus: Corpus,
    pub total_facts: usize,
    pub already_valid_facts: usize,
    pub diagnosis: Vec<PairedFactDiagnosis>,
    pub excluded_facts: Vec<String>,
    pub excluded_questions: Vec<String>,
}

impl PairedCorpus {
    /// Produces the sanitized `quality/sky-layer5-paired-corpus-<date>.json` payload (never
    /// includes `fp` or source code snippets).
    pub fn diagnosis_value(&self, manifest_sha256: &str) -> Value {
        let mut by_cause: BTreeMap<&str, usize> = BTreeMap::new();
        let mut by_rule: BTreeMap<&str, usize> = BTreeMap::new();
        for entry in &self.diagnosis {
            *by_cause.entry(entry.cause).or_default() += 1;
            *by_rule.entry(entry.rule).or_default() += 1;
        }
        json!({
            "decision": "5-Q1",
            "manifest_sha256": manifest_sha256,
            "total_facts": self.total_facts,
            "indexed_facts": self.corpus.facts.len(),
            "already_valid_facts": self.already_valid_facts,
            "normalized_facts": self.diagnosis.iter().filter(|d| d.verified_after).count(),
            "excluded_facts": self.excluded_facts,
            "total_questions": self.corpus.questions.len() + self.excluded_questions.len(),
            "active_questions": self.corpus.questions.len(),
            "excluded_questions": self.excluded_questions,
            "summary_by_cause": {
                "(i)_corpus_format_outside_contract": by_cause.get("(i)").copied().unwrap_or(0),
                "(ii)_legitimate_sky_refusal": by_cause.get("(ii)").copied().unwrap_or(0),
                "(iii)_sky_defect": by_cause.get("(iii)").copied().unwrap_or(0),
            },
            "summary_by_rule": by_rule,
            "entries": self.diagnosis,
        })
    }
}
