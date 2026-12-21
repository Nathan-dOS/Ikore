//! Passive context-efficiency and redundancy telemetry for Feature 28 measurements.
//!
//! Strictly passive: inspects only completed SQLite artifacts and local CLI rollout metadata
//! using IDs, revisions, byte intervals, byte sizes, SHA-256 digests, tool categories, and
//! usage counters. Never alters prompts, context assembly, execution order, frozen revisions,
//! or benchmark scores, and never persists raw prompts, completions, or sensitive text.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use ikore_core::orchestration::ContentSha256;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::live_codex::CodexTurnUsage;

/// Short 16-hex SHA-256 prefix for privacy-preserving deduplication & lineage tracking.
#[must_use]
pub fn digest_hex16(bytes: &[u8]) -> String {
    ContentSha256::of(bytes).as_str()[..16].to_owned()
}

/// A half-open byte interval `[start_byte, end_byte)` of a specific evidence item at a revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceSpan {
    pub evidence_id: String,
    pub revision: String,
    pub start_byte: u64,
    pub end_byte: u64,
    pub sha256: String,
}

/// Overlap-safe summary of repeated evidence spans inside one request or across turns.
///
/// Overlapping slices of the same `(evidence_id, revision)` are merged before computing unique
/// coverage so an overlapping range is never double-counted as extra repeated bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepetitionSummary {
    /// Union of covered byte intervals across all `(evidence_id, revision)` pairs.
    pub unique_covered_bytes: u64,
    /// Raw sum of all delivered span lengths (each occurrence counted).
    pub total_delivered_span_bytes: u64,
    /// Bytes delivered more than once (`total_delivered_span_bytes - unique_covered_bytes`).
    /// Never conflated with provider token or quota savings.
    pub repeated_bytes_deduped: u64,
    /// Distinct `(evidence_id@revision)` keys that appeared more than once or overlapped.
    pub repeated_evidence_keys: Vec<String>,
}

/// Computes overlap-safe repetition metrics over byte intervals grouped by `(evidence_id, revision)`.
#[must_use]
pub fn summarize_evidence_repetition(spans: &[EvidenceSpan]) -> RepetitionSummary {
    let mut by_key: BTreeMap<(String, String), Vec<(u64, u64)>> = BTreeMap::new();
    let mut total_delivered = 0u64;
    for span in spans {
        if span.end_byte <= span.start_byte {
            continue;
        }
        let len = span.end_byte.saturating_sub(span.start_byte);
        total_delivered = total_delivered.saturating_add(len);
        by_key
            .entry((span.evidence_id.clone(), span.revision.clone()))
            .or_default()
            .push((span.start_byte, span.end_byte));
    }

    let mut unique_covered = 0u64;
    let mut repeated_keys = Vec::new();

    for ((id, rev), mut intervals) in by_key {
        let raw_key_bytes: u64 = intervals
            .iter()
            .map(|(s, e)| e.saturating_sub(*s))
            .fold(0u64, u64::saturating_add);
        intervals.sort_unstable();
        let mut merged_bytes = 0u64;
        let mut cur_start = intervals[0].0;
        let mut cur_end = intervals[0].1;
        for &(s, e) in &intervals[1..] {
            if s <= cur_end {
                cur_end = cur_end.max(e);
            } else {
                merged_bytes = merged_bytes.saturating_add(cur_end.saturating_sub(cur_start));
                cur_start = s;
                cur_end = e;
            }
        }
        merged_bytes = merged_bytes.saturating_add(cur_end.saturating_sub(cur_start));
        unique_covered = unique_covered.saturating_add(merged_bytes);
        if raw_key_bytes > merged_bytes {
            repeated_keys.push(format!("{id}@{rev}"));
        }
    }

    RepetitionSummary {
        unique_covered_bytes: unique_covered,
        total_delivered_span_bytes: total_delivered,
        repeated_bytes_deduped: total_delivered.saturating_sub(unique_covered),
        repeated_evidence_keys: repeated_keys,
    }
}

/// Sanitized artifact metadata extracted from SQLite without storing raw text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactTelemetry {
    pub artifact_id: String,
    pub artifact_type: String,
    pub version: u32,
    pub revision: String,
    pub origin: String,
    pub recipients: Vec<String>,
    pub bytes: u64,
    pub sha256: String,
    pub contract_expansion_required: bool,
    pub expansion_reason: Option<String>,
}

/// Cross-request artifact sharing summary across distinct attempts or executions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedArtifactSummary {
    pub artifact_type: String,
    pub sha256: String,
    pub bytes: u64,
    pub request_count: usize,
    pub distinct_agents: Vec<String>,
}

/// Distinct measured byte layers (never mixed with provider tokens or quota percentages).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasuredByteBreakdown {
    pub fixed_instructions_bytes: Option<u64>,
    pub fixed_instructions_sha256: Option<String>,
    pub original_input_bytes: Option<u64>,
    pub original_input_sha256: Option<String>,
    pub brief_bytes: Option<u64>,
    pub brief_sha256: Option<String>,
    pub plan_bytes: Option<u64>,
    pub plan_sha256: Option<String>,
    pub architecture_context_bytes: Option<u64>,
    pub architecture_context_sha256: Option<String>,
    pub path_c_schema_bytes: Option<u64>,
    pub cli_harness_bytes: Option<u64>,
    pub agents_md_injected_bytes: Option<u64>,
    /// Total bytes actually delivered into the model prompt.
    pub delivered_bytes: u64,
    /// Total bytes available in local artifacts/context for this step (when observable).
    pub available_bytes: Option<u64>,
    /// Total bytes returned by tools / Sky consultations during this attempt.
    pub consulted_bytes: u64,
}

/// Tool call and observable evidence re-fetch counters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallTelemetry {
    pub total_calls: u32,
    pub by_category: BTreeMap<String, u32>,
    pub observable_refetches: u32,
    pub refetched_digests: Vec<String>,
}

/// Passive telemetry record for a single execution/step/agent/attempt.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassiveAttemptTelemetry {
    pub schema_version: u32,
    pub trial_id: String,
    pub execution_id: String,
    pub step: String,
    pub agent_id: String,
    pub attempt: u32,
    pub native_session_id: Option<String>,
    pub requested_model: Option<String>,
    pub observed_model: Option<String>,
    pub evidence_source: Option<String>,
    /// Measured UTF-8 byte counts (exact observed bytes).
    pub measured_bytes: MeasuredByteBreakdown,
    /// Explicitly separated rough byte-based token estimate (`delivered_bytes / 4`).
    pub estimated_input_tokens_from_bytes: Option<u64>,
    /// Provider-reported token counters (`None` when unavailable; never guessed).
    pub provider_tokens: Option<CodexTurnUsage>,
    /// Number of internal LLM API roundtrips observed inside one CLI turn (e.g. tool loops).
    pub internal_subcalls: Option<u32>,
    /// Provider-reported quota windows before/after (never inferred from repeated text).
    pub quota_before: Value,
    pub quota_after: Value,
    pub artifacts: Vec<ArtifactTelemetry>,
    pub intra_request_repetition: RepetitionSummary,
    pub tools: ToolCallTelemetry,
    /// Explicit register of any indicator unavailable without altering measured behavior.
    pub limitations: Vec<String>,
}

/// Computes cross-request artifact sharing across a slice of passive attempt records.
#[must_use]
pub fn summarize_cross_request_sharing(
    attempts: &[PassiveAttemptTelemetry],
) -> Vec<SharedArtifactSummary> {
    #[derive(Default)]
    struct Acc {
        bytes: u64,
        requests: BTreeSet<String>,
        agents: BTreeSet<String>,
    }
    let mut map: BTreeMap<(String, String), Acc> = BTreeMap::new();
    for att in attempts {
        let req_key = format!("{}:{}:{}", att.trial_id, att.execution_id, att.attempt);
        for art in &att.artifacts {
            let entry = map
                .entry((art.artifact_type.clone(), art.sha256.clone()))
                .or_default();
            entry.bytes = entry.bytes.max(art.bytes);
            entry.requests.insert(req_key.clone());
            entry.agents.insert(att.agent_id.clone());
            for r in &art.recipients {
                entry.agents.insert(r.clone());
            }
        }
    }
    map.into_iter()
        .filter(|(_, acc)| acc.requests.len() > 1 || acc.agents.len() > 1)
        .map(|((artifact_type, sha256), acc)| SharedArtifactSummary {
            artifact_type,
            sha256,
            bytes: acc.bytes,
            request_count: acc.requests.len(),
            distinct_agents: acc.agents.into_iter().collect(),
        })
        .collect()
}

/// Locates a Codex rollout JSONL file matching `session_id` under `sessions_root`.
#[must_use]
pub fn find_codex_rollout(sessions_root: &Path, session_id: &str) -> Option<PathBuf> {
    if session_id.trim().is_empty() || !sessions_root.is_dir() {
        return None;
    }
    let suffix = format!("-{session_id}.jsonl");
    walkdir::WalkDir::new(sessions_root)
        .max_depth(4)
        .into_iter()
        .flatten()
        .find(|e| {
            e.file_type().is_file()
                && e.file_name()
                    .to_str()
                    .is_some_and(|name| name.ends_with(&suffix))
        })
        .map(walkdir::DirEntry::into_path)
}

/// Passively inspects a Codex rollout JSONL file to extract measured byte sizes, section hashes,
/// tool call categories, observable evidence re-fetches, sub-call count, and provider usage.
/// Never returns raw prompt or completion text.
pub fn inspect_codex_rollout_passive(
    rollout_path: &Path,
    telemetry: &mut PassiveAttemptTelemetry,
) -> Result<(), String> {
    let file = File::open(rollout_path).map_err(|e| e.to_string())?;
    let mut harness_bytes = 0u64;
    let mut agents_md_bytes = 0u64;
    let mut delivered_bytes = 0u64;
    let mut consulted_bytes = 0u64;
    let mut subcalls = 0u32;
    let mut seen_tool_queries: BTreeSet<(String, String)> = BTreeSet::new();
    let mut spans: Vec<EvidenceSpan> = Vec::new();
    let mut last_total_usage: Option<CodexTurnUsage> = None;
    let mut last_rate_limits: Option<Value> = None;
    let mut first_rate_limits: Option<Value> = None;

    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let t = v.get("type").and_then(Value::as_str);
        let p = v.get("payload").unwrap_or(&Value::Null);
        let pt = p.get("type").and_then(Value::as_str);

        match (t, pt) {
            (Some("session_meta"), _) => {
                if let Some(bi) = p.get("base_instructions") {
                    let b = serde_json::to_vec(bi).map_or(0, |v| v.len() as u64);
                    harness_bytes = harness_bytes.saturating_add(b);
                    delivered_bytes = delivered_bytes.saturating_add(b);
                }
            }
            (Some("turn_context"), _) => {
                if telemetry.observed_model.is_none() {
                    telemetry.observed_model =
                        p.get("model").and_then(Value::as_str).map(str::to_owned);
                }
            }
            (Some("response_item"), Some("additional_tools")) => {
                if let Some(tools) = p.get("tools") {
                    let b = serde_json::to_vec(tools).map_or(0, |v| v.len() as u64);
                    harness_bytes = harness_bytes.saturating_add(b);
                    delivered_bytes = delivered_bytes.saturating_add(b);
                }
            }
            (Some("response_item"), Some("message")) => {
                let role = p.get("role").and_then(Value::as_str).unwrap_or("");
                let Some(parts) = p.get("content").and_then(Value::as_array) else {
                    continue;
                };
                for part in parts {
                    let Some(txt) = part.get("text").and_then(Value::as_str) else {
                        continue;
                    };
                    let bytes = txt.len() as u64;
                    match role {
                        "developer" => {
                            harness_bytes = harness_bytes.saturating_add(bytes);
                            delivered_bytes = delivered_bytes.saturating_add(bytes);
                        }
                        "user" => {
                            delivered_bytes = delivered_bytes.saturating_add(bytes);
                            if txt.starts_with("# AGENTS.md instructions") {
                                agents_md_bytes = agents_md_bytes.saturating_add(bytes);
                                spans.push(EvidenceSpan {
                                    evidence_id: "AGENTS.md".into(),
                                    revision: "injected".into(),
                                    start_byte: 0,
                                    end_byte: bytes,
                                    sha256: digest_hex16(txt.as_bytes()),
                                });
                            } else if txt.contains("<system>") && txt.contains("<user>") {
                                classify_ikore_prompt_sections(
                                    txt,
                                    &mut telemetry.measured_bytes,
                                    &mut spans,
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
            (Some("response_item"), Some("custom_tool_call")) => {
                let name = p.get("name").and_then(Value::as_str).unwrap_or("unknown");
                let category = classify_tool_category(name);
                telemetry.tools.total_calls = telemetry.tools.total_calls.saturating_add(1);
                *telemetry
                    .tools
                    .by_category
                    .entry(category.clone())
                    .or_insert(0) += 1;
                let input_str = p.get("input").map(|v| v.to_string()).unwrap_or_default();
                let key_digest = digest_hex16(input_str.as_bytes());
                if !seen_tool_queries.insert((category, key_digest.clone())) {
                    telemetry.tools.observable_refetches =
                        telemetry.tools.observable_refetches.saturating_add(1);
                    telemetry.tools.refetched_digests.push(key_digest);
                }
            }
            (Some("response_item"), Some("custom_tool_call_output")) => {
                if let Some(out) = p.get("output") {
                    let b = serde_json::to_vec(out).map_or(0, |v| v.len() as u64);
                    consulted_bytes = consulted_bytes.saturating_add(b);
                }
            }
            (Some("event_msg"), Some("token_count")) => {
                subcalls = subcalls.saturating_add(1);
                if let Some(total) = p.pointer("/info/total_token_usage") {
                    let input = total
                        .get("input_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let cached = total
                        .get("cached_input_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let output = total
                        .get("output_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let reasoning = total
                        .get("reasoning_output_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    last_total_usage = Some(CodexTurnUsage {
                        input_tokens: input,
                        cached_input_tokens: cached,
                        output_tokens: output,
                        reasoning_output_tokens: reasoning,
                        total_tokens: input.saturating_add(output),
                    });
                }
                if let Some(rl) = p.get("rate_limits")
                    && !rl.is_null()
                {
                    let wrapped = json!({
                        "source": "codex_rollout_rate_limits",
                        "observedAt": v.get("timestamp"),
                        "rateLimits": rl,
                    });
                    if first_rate_limits.is_none() {
                        first_rate_limits = Some(wrapped.clone());
                    }
                    last_rate_limits = Some(wrapped);
                }
            }
            _ => {}
        }
    }

    telemetry.measured_bytes.cli_harness_bytes = Some(harness_bytes);
    telemetry.measured_bytes.agents_md_injected_bytes = Some(agents_md_bytes);
    telemetry.measured_bytes.delivered_bytes = delivered_bytes;
    telemetry.measured_bytes.consulted_bytes = consulted_bytes;
    telemetry.estimated_input_tokens_from_bytes = Some(delivered_bytes / 4);
    telemetry.internal_subcalls = (subcalls > 0).then_some(subcalls);
    if telemetry.provider_tokens.is_none() {
        telemetry.provider_tokens = last_total_usage;
    }
    if telemetry.quota_before.is_null()
        && let Some(rl) = first_rate_limits
    {
        telemetry.quota_before = rl;
    }
    if telemetry.quota_after.is_null()
        && let Some(rl) = last_rate_limits
    {
        telemetry.quota_after = rl;
    }
    telemetry.intra_request_repetition = summarize_evidence_repetition(&spans);
    Ok(())
}

fn classify_tool_category(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if lower == "exec" || lower.contains("shell") {
        "cli_exec".into()
    } else if lower.contains("sky") || lower.contains("star") || lower.contains("constellation") {
        "sky_tool".into()
    } else if lower.contains("read") || lower.contains("grep") || lower.contains("search") {
        "read_search".into()
    } else {
        format!("other:{lower}")
    }
}

fn classify_ikore_prompt_sections(
    txt: &str,
    mb: &mut MeasuredByteBreakdown,
    spans: &mut Vec<EvidenceSpan>,
) {
    if let (Some(s_start), Some(s_end)) = (txt.find("<system>"), txt.find("</system>"))
        && s_end > s_start + 8
    {
        let slice = &txt[s_start + 8..s_end];
        mb.fixed_instructions_bytes = Some(slice.len() as u64);
        mb.fixed_instructions_sha256 = Some(digest_hex16(slice.as_bytes()));
    }
    if let Some(u_end) = txt.find("</user>") {
        let after = &txt[u_end + 7..];
        if !after.trim().is_empty() {
            mb.path_c_schema_bytes = Some(after.len() as u64);
        }
    }
    // Extract well-known Forge/Pipeline markdown sections by heading boundaries (sizes & hashes only).
    let section_headers = [
        ("## Task input", "original_input"),
        ("## Brief", "brief"),
        ("## Feature brief", "brief"),
        ("## Plan", "plan"),
        ("## Feature plan", "plan"),
        ("## Architecture", "architecture"),
        ("### Architecture", "architecture"),
        ("## The project's facts", "architecture"),
        ("## Project principles", "principles"),
    ];
    let lines: Vec<&str> = txt.lines().collect();
    let mut current_kind: Option<&str> = None;
    let mut buf = String::new();
    let flush = |kind: &str,
                 content: &str,
                 mb: &mut MeasuredByteBreakdown,
                 spans: &mut Vec<EvidenceSpan>| {
        if content.is_empty() {
            return;
        }
        let b = content.len() as u64;
        let h = digest_hex16(content.as_bytes());
        match kind {
            "original_input" => {
                mb.original_input_bytes =
                    Some(mb.original_input_bytes.unwrap_or(0).saturating_add(b));
                mb.original_input_sha256.get_or_insert(h.clone());
            }
            "brief" => {
                mb.brief_bytes = Some(mb.brief_bytes.unwrap_or(0).saturating_add(b));
                mb.brief_sha256.get_or_insert(h.clone());
            }
            "plan" => {
                mb.plan_bytes = Some(mb.plan_bytes.unwrap_or(0).saturating_add(b));
                mb.plan_sha256.get_or_insert(h.clone());
            }
            "architecture" => {
                mb.architecture_context_bytes =
                    Some(mb.architecture_context_bytes.unwrap_or(0).saturating_add(b));
                mb.architecture_context_sha256.get_or_insert(h.clone());
            }
            _ => {}
        }
        spans.push(EvidenceSpan {
            evidence_id: kind.to_owned(),
            revision: h.clone(),
            start_byte: 0,
            end_byte: b,
            sha256: h,
        });
    };
    for line in lines {
        if let Some((_, kind)) = section_headers
            .iter()
            .find(|(prefix, _)| line.starts_with(prefix))
        {
            if let Some(prev) = current_kind.take() {
                flush(prev, &buf, mb, spans);
                buf.clear();
            }
            current_kind = Some(kind);
        } else if (line.starts_with("## ") || line.starts_with("</user>"))
            && let Some(prev) = current_kind.take()
        {
            flush(prev, &buf, mb, spans);
            buf.clear();
        }
        if current_kind.is_some() {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    if let Some(prev) = current_kind.take() {
        flush(prev, &buf, mb, spans);
    }
}

/// Passively collects per-attempt telemetry from an Ikore temporary SQLite database and any
/// correlated Codex rollout JSONL files. Never mutates database state.
pub fn collect_passive_trial_telemetry(
    trial_id: &str,
    db_path: &Path,
    codex_sessions_root: Option<&Path>,
) -> Vec<PassiveAttemptTelemetry> {
    let Ok(db) = Connection::open(db_path) else {
        return Vec::new();
    };
    let mut artifacts = Vec::new();
    // 1. Forge creation artifacts (V110 schema: creation_id, kind, version, artifact_json).
    if let Ok(mut stmt) = db.prepare(
        "SELECT creation_id, kind, version, artifact_json
           FROM forge_creation_artifacts
          ORDER BY created_at ASC",
    ) && let Ok(rows) = stmt.query_map([], |r| {
        let creation_id: String = r.get(0)?;
        let kind: String = r.get(1)?;
        let ver: u32 = r.get(2)?;
        let content: String = r.get(3)?;
        let origin = match kind.as_str() {
            "brief" => "amber",
            "plan" => "compass",
            "plan_check" => "compass_check",
            "assessment" => "sextant",
            "preflight_inputs" => "preparar",
            _ => "forge",
        }
        .to_owned();
        Ok(ArtifactTelemetry {
            artifact_id: format!("{creation_id}:{kind}:v{ver}"),
            artifact_type: kind,
            version: ver,
            revision: format!("v{ver}"),
            origin,
            recipients: Vec::new(),
            bytes: content.len() as u64,
            sha256: digest_hex16(content.as_bytes()),
            contract_expansion_required: false,
            expansion_reason: None,
        })
    }) {
        artifacts.extend(rows.flatten());
    }
    // 2. Forge architecture context (V113 schema: creation_id, base, context_json).
    if let Ok(mut stmt) = db.prepare(
        "SELECT creation_id, base, context_json
           FROM forge_creation_architecture",
    ) && let Ok(rows) = stmt.query_map([], |r| {
        let creation_id: String = r.get(0)?;
        let base: String = r.get(1)?;
        let content: String = r.get(2)?;
        Ok(ArtifactTelemetry {
            artifact_id: format!("{creation_id}:architecture:base-{base}"),
            artifact_type: "architecture_context".into(),
            version: 1,
            revision: format!("base-{base}"),
            origin: "preparar".into(),
            recipients: vec!["amber".into(), "compass".into(), "sextant".into()],
            bytes: content.len() as u64,
            sha256: digest_hex16(content.as_bytes()),
            contract_expansion_required: false,
            expansion_reason: None,
        })
    }) {
        artifacts.extend(rows.flatten());
    }
    // 3. Pipeline handoff artifacts (V97 schema: exact producer -> recipient edges).
    if let Ok(mut stmt) = db.prepare(
        "SELECT id, node_run_id, producer_agent, recipient_agent, COALESCE(artifact_type, format), content
           FROM pipeline_artifacts
          ORDER BY created_at ASC",
    ) && let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
        ))
    }) {
        let mut grouped: BTreeMap<(String, String, String), ArtifactTelemetry> = BTreeMap::new();
        for (id, node_run_id, producer, recipient, kind, content) in rows.flatten() {
            let hash = digest_hex16(content.as_bytes());
            let bytes = content.len() as u64;
            let key = (node_run_id, kind.clone(), hash.clone());
            let entry = grouped.entry(key).or_insert_with(|| ArtifactTelemetry {
                artifact_id: id,
                artifact_type: kind,
                version: 1,
                revision: hash.clone(),
                origin: producer,
                recipients: Vec::new(),
                bytes,
                sha256: hash,
                contract_expansion_required: false,
                expansion_reason: None,
            });
            if !entry.recipients.contains(&recipient) {
                entry.recipients.push(recipient);
            }
        }
        artifacts.extend(grouped.into_values());
    }
    // Optional seed input size & hash from `forge_creations` (without storing raw seed text).
    let seed_meta: Option<(u64, String)> = db
        .query_row(
            "SELECT seed_text FROM forge_creations ORDER BY created_at ASC LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .map(|s| (s.len() as u64, digest_hex16(s.as_bytes())));
    let available_artifact_bytes: u64 = artifacts
        .iter()
        .map(|a| a.bytes)
        .fold(0u64, u64::saturating_add);

    let mut out = Vec::new();
    let Ok(mut stmt) = db.prepare(
        "SELECT t.id, COALESCE(r.execution_id, t.id), COALESCE(r.agent_id, t.agent_role, 'unknown'),
                COALESCE(r.run_index, 1), t.native_session_id, t.model, t.observed_model,
                (SELECT o.evidence_source FROM terminal_model_observations o
                  WHERE o.run_id = t.id AND o.is_generation = 1
                  ORDER BY o.ordinal DESC LIMIT 1),
                u.input_tokens, u.cache_read_tokens, u.output_tokens, u.reasoning_tokens, u.total_tokens
           FROM terminal_runs t
           LEFT JOIN pipeline_node_runs r ON r.terminal_run_id = t.id
           LEFT JOIN token_usage_records u ON u.source_id = t.id
          ORDER BY t.created_at ASC",
    ) else {
        return out;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        let exec_id: String = r.get(1)?;
        let agent_id: String = r.get(2)?;
        let attempt: u32 = r.get(3)?;
        let session_id: Option<String> = r.get(4)?;
        let req_model: Option<String> = r.get(5)?;
        let obs_model: Option<String> = r.get(6)?;
        let ev_source: Option<String> = r.get(7)?;
        let in_tok: Option<i64> = r.get(8)?;
        let cache_tok: Option<i64> = r.get(9)?;
        let out_tok: Option<i64> = r.get(10)?;
        let reas_tok: Option<i64> = r.get(11)?;
        let tot_tok: Option<i64> = r.get(12)?;
        let usage = tot_tok.map(|tot| CodexTurnUsage {
            input_tokens: u64::try_from(in_tok.unwrap_or(0)).unwrap_or(0),
            cached_input_tokens: u64::try_from(cache_tok.unwrap_or(0)).unwrap_or(0),
            output_tokens: u64::try_from(out_tok.unwrap_or(0)).unwrap_or(0),
            reasoning_output_tokens: u64::try_from(reas_tok.unwrap_or(0)).unwrap_or(0),
            total_tokens: u64::try_from(tot).unwrap_or(0),
        });
        Ok(PassiveAttemptTelemetry {
            schema_version: 1,
            trial_id: trial_id.to_owned(),
            execution_id: exec_id,
            step: agent_id.clone(),
            agent_id,
            attempt,
            native_session_id: session_id,
            requested_model: req_model,
            observed_model: obs_model,
            evidence_source: ev_source,
            measured_bytes: MeasuredByteBreakdown {
                original_input_bytes: seed_meta.as_ref().map(|(b, _)| *b),
                original_input_sha256: seed_meta.as_ref().map(|(_, h)| h.clone()),
                available_bytes: (available_artifact_bytes > 0).then_some(available_artifact_bytes),
                ..Default::default()
            },
            provider_tokens: usage,
            artifacts: artifacts.clone(),
            ..Default::default()
        })
    }) else {
        return out;
    };

    for mut rec in rows.flatten() {
        if let (Some(root), Some(sid)) = (codex_sessions_root, rec.native_session_id.as_deref()) {
            if let Some(rollout) = find_codex_rollout(root, sid) {
                if let Err(err) = inspect_codex_rollout_passive(&rollout, &mut rec) {
                    rec.limitations.push(format!("rollout_parse_error: {err}"));
                }
            } else {
                rec.limitations.push(
                    "codex_rollout_unavailable: per-subcall and CLI harness bytes not observable"
                        .into(),
                );
            }
        } else {
            rec.limitations.push(
                "no_codex_rollout_session: per-subcall and CLI harness bytes not observable".into(),
            );
        }
        out.push(rec);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlap_safe_repetition_merges_overlapping_intervals_without_double_counting() {
        let spans = vec![
            EvidenceSpan {
                evidence_id: "src/lib.rs".into(),
                revision: "rev1".into(),
                start_byte: 0,
                end_byte: 100,
                sha256: "aaaa".into(),
            },
            // Overlaps [50, 100) with first span and extends to 150 -> union is [0, 150) = 150 bytes.
            // Total delivered = 100 + 100 = 200; repeated deduped = 50 (only the overlap!).
            EvidenceSpan {
                evidence_id: "src/lib.rs".into(),
                revision: "rev1".into(),
                start_byte: 50,
                end_byte: 150,
                sha256: "bbbb".into(),
            },
            // Different revision is tracked independently (not collapsed into rev1).
            EvidenceSpan {
                evidence_id: "src/lib.rs".into(),
                revision: "rev2".into(),
                start_byte: 0,
                end_byte: 100,
                sha256: "cccc".into(),
            },
        ];
        let summary = summarize_evidence_repetition(&spans);
        assert_eq!(summary.unique_covered_bytes, 250);
        assert_eq!(summary.total_delivered_span_bytes, 300);
        assert_eq!(summary.repeated_bytes_deduped, 50);
        assert_eq!(summary.repeated_evidence_keys, vec!["src/lib.rs@rev1"]);
    }

    #[test]
    fn passive_rollout_inspector_extracts_sections_refetches_and_keeps_metrics_separate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-test-sid1.jsonl");
        let user_prompt = concat!(
            "<system>Fixed instructions</system>\n",
            "<user>\n",
            "## Task input\nSeed text\n",
            "## Brief\nBrief body\n",
            "## Plan\nPlan body\n",
            "## Architecture\nArch rules\n",
            "</user>\n",
            "Path C schema payload"
        );
        let lines = [
            json!({"type":"session_meta","payload":{"id":"sid1","base_instructions":{"text":"base"}}}),
            json!({"type":"turn_context","payload":{"turn_id":"t1","model":"gpt-6-luna","effort":"low"}}),
            json!({"type":"response_item","payload":{"type":"additional_tools","tools":[{"name":"exec"}]}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"# AGENTS.md instructions for tmp\nrule"}]}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":user_prompt}]}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","input":"same-query"}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call_output","output":"out1"}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","input":"same-query"}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call_output","output":"out2"}}),
            json!({"type":"event_msg","timestamp":"2026-12-21T12:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":50,"reasoning_output_tokens":10}},"rate_limits":{"secondary":{"used_percent":94.0}}}}),
        ];
        std::fs::write(
            &path,
            lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();

        let mut rec = PassiveAttemptTelemetry::default();
        inspect_codex_rollout_passive(&path, &mut rec).unwrap();
        assert_eq!(rec.observed_model.as_deref(), Some("gpt-6-luna"));
        assert_eq!(rec.measured_bytes.fixed_instructions_bytes, Some(18));
        assert!(rec.measured_bytes.original_input_bytes.unwrap() > 0);
        assert!(rec.measured_bytes.brief_bytes.unwrap() > 0);
        assert!(rec.measured_bytes.plan_bytes.unwrap() > 0);
        assert!(rec.measured_bytes.architecture_context_bytes.unwrap() > 0);
        assert!(rec.measured_bytes.path_c_schema_bytes.unwrap() > 0);
        assert!(rec.measured_bytes.agents_md_injected_bytes.unwrap() > 0);
        assert_eq!(rec.tools.total_calls, 2);
        assert_eq!(rec.tools.by_category.get("cli_exec"), Some(&2));
        assert_eq!(rec.tools.observable_refetches, 1);
        assert_eq!(rec.provider_tokens.as_ref().unwrap().total_tokens, 1050);
        assert_eq!(
            rec.provider_tokens.as_ref().unwrap().cached_input_tokens,
            400
        );
        assert_eq!(
            rec.provider_tokens
                .as_ref()
                .unwrap()
                .reasoning_output_tokens,
            10
        );
        assert_eq!(rec.internal_subcalls, Some(1));
        assert_eq!(
            rec.quota_after
                .pointer("/rateLimits/secondary/used_percent"),
            Some(&json!(94.0))
        );
    }

    #[test]
    fn cross_request_sharing_detects_shared_artifact_digests_without_raw_text() {
        let art = ArtifactTelemetry {
            artifact_id: "a1".into(),
            artifact_type: "brief".into(),
            version: 1,
            revision: "v1".into(),
            origin: "amber".into(),
            recipients: vec!["compass".into()],
            bytes: 420,
            sha256: "deadbeef12345678".into(),
            contract_expansion_required: false,
            expansion_reason: None,
        };
        let a = PassiveAttemptTelemetry {
            trial_id: "t1".into(),
            execution_id: "e1".into(),
            agent_id: "compass".into(),
            attempt: 1,
            artifacts: vec![art.clone()],
            ..Default::default()
        };
        let b = PassiveAttemptTelemetry {
            trial_id: "t1".into(),
            execution_id: "e1".into(),
            agent_id: "sextant".into(),
            attempt: 2,
            artifacts: vec![art],
            ..Default::default()
        };
        let shared = summarize_cross_request_sharing(&[a, b]);
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].artifact_type, "brief");
        assert_eq!(shared[0].request_count, 2);
        assert_eq!(shared[0].distinct_agents, vec!["compass", "sextant"]);
    }

    #[test]
    fn collect_passive_trial_telemetry_reads_real_v97_v110_v113_sqlite_schema() {
        struct NoopSink;
        impl ikore_core::llm::LlmEventSink for NoopSink {
            fn emit(&self, _: &ikore_core::llm::LlmEventEnvelope) {}
        }

        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let deps = ikore_core::AppCoreDependencies::default();
        let service =
            ikore_core::persistence_service::PersistenceService::initialize_with_dependencies(
                dir.path(),
                std::sync::Arc::new(NoopSink),
                std::sync::Arc::new(crate::MemoryCredentialStore::default()),
                std::sync::Arc::new(crate::FixedEmbeddingGateway::default()),
                deps.clock,
                deps.jitter,
                deps.http_client,
            )
            .unwrap();
        let project = service
            .create_project(ikore_core::persistence_service::CreateProjectRequest {
                workspace_path: ws.to_string_lossy().into_owned(),
                name: Some("Telemetry Test".into()),
            })
            .unwrap()
            .project
            .id;
        let db = Connection::open(service.database_path()).unwrap();
        db.execute(
            "INSERT INTO pipeline_executions(id,project_id,pipeline_id,storage,relative_path,content_sha256,definition_json,trigger_kind,origin,status,created_at,updated_at)
             VALUES('exec-1',?1,'builtin:create-feature','app','builtin','abc','{}','manual','developer','completed','2026-12-21T00:00:00Z','2026-12-21T00:00:01Z')",
            [&project],
        )
        .unwrap();
        db.execute(
            "INSERT INTO terminal_runs(id,project_id,slot_kind,agent_role,origin,execution_mode,backend,model,observed_model,native_session_id,status,created_at,updated_at)
             VALUES('tr-1',?1,'canonical','integrator','pipeline','cli_process','codex','gpt-6-luna','gpt-6-luna','sid-test','completed','2026-12-21T00:00:00Z','2026-12-21T00:00:01Z')",
            [&project],
        )
        .unwrap();
        db.execute(
            "INSERT INTO token_usage_records(source_kind,source_id,unit_key,project_id,transport,provider_id,requested_model,observed_model,input_tokens,output_tokens,total_tokens,cache_read_tokens,reasoning_tokens,quality,started_at,updated_at)
             VALUES('terminal_run','tr-1','turn-1',?1,'cli','codex','gpt-6-luna','gpt-6-luna',1200,80,1280,600,12,'complete','2026-12-21T00:00:00Z','2026-12-21T00:00:01Z')",
            [&project],
        )
        .unwrap();
        db.execute(
            "INSERT INTO pipeline_node_runs(id,execution_id,agent_id,run_index,agent_version,agent_json,status,terminal_run_id,created_at)
             VALUES('nr-1','exec-1','amber',1,'v1','{}','completed','tr-1','2026-12-21T00:00:00Z')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO pipeline_artifacts(id,execution_id,node_run_id,producer_agent,recipient_agent,artifact_type,format,content,created_at)
             VALUES('pa-1','exec-1','nr-1','amber','compass','brief','json','{\"goal\":\"test\"}','2026-12-21T00:00:01Z'),
                   ('pa-2','exec-1','nr-1','amber','sextant','brief','json','{\"goal\":\"test\"}','2026-12-21T00:00:01Z')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO forge_creations(id,project_id,feature_id,execution_id,seed_kind,seed_text,frozen_json,models_json,budget_tokens,budget_ms,step,created_at,updated_at)
             VALUES('cr-1',?1,'feat-1','exec-1','text','Build feature X','{}','{}',400000,60000,'done','2026-12-21T00:00:00Z','2026-12-21T00:00:01Z')",
            [&project],
        )
        .unwrap();
        db.execute(
            "INSERT INTO forge_creation_artifacts(creation_id,kind,version,artifact_json,created_at)
             VALUES('cr-1','brief',1,'{\"goal\":\"test\"}','2026-12-21T00:00:01Z')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO forge_creation_architecture(creation_id,base,context_json)
             VALUES('cr-1','C','{\"base\":\"C\",\"parts\":[],\"stars\":[],\"rules\":[]}')",
            [],
        )
        .unwrap();
        drop(db);

        let rows = collect_passive_trial_telemetry("forge/R4/test", service.database_path(), None);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.agent_id, "amber");
        assert_eq!(row.observed_model.as_deref(), Some("gpt-6-luna"));
        assert_eq!(row.provider_tokens.as_ref().unwrap().total_tokens, 1280);
        assert_eq!(
            row.provider_tokens.as_ref().unwrap().cached_input_tokens,
            600
        );
        assert_eq!(
            row.provider_tokens
                .as_ref()
                .unwrap()
                .reasoning_output_tokens,
            12
        );
        assert_eq!(row.measured_bytes.original_input_bytes, Some(15));
        assert!(row.artifacts.iter().any(|a| a.artifact_type == "brief"
            && a.origin == "amber"
            && a.recipients == vec!["compass", "sextant"]));
        assert!(
            row.artifacts
                .iter()
                .any(|a| a.artifact_type == "architecture_context" && a.revision == "base-C")
        );
        assert!(
            row.limitations
                .iter()
                .any(|l| l.contains("no_codex_rollout_session"))
        );
        // Confirm serialized JSON contains no raw seed or artifact content text.
        let encoded = serde_json::to_string(row).unwrap();
        assert!(!encoded.contains("Build feature X"));
        assert!(!encoded.contains("\"goal\":\"test\""));
    }
}
