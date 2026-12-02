//! Provisional Layer `4.0` walking-skeleton implementation inside `ikore-sky`.
//!
//! Covers the minimum real path from an Observatory on disk through validation,
//! binary vector indexing, `project` search, and MCP tool result framing without
//! implementing or replacing any public function owned by slices `4a`–`4i`.
//! Every piece in this module is temporary and will be deleted by the end of `4e`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::coordinates::{CoordinateState, StarState};
use crate::index::{BinaryVector, EmbeddingProvider, IndexError};
use crate::observatory::{
    ConstellationId, ConstellationType, LineType, StarId, StarKind, StarRevisionBase,
};
use crate::search::{
    CoordinateProjection, QueryResultGroup, SearchBudget, SearchQuery, SearchRequest,
    SearchResponse, StarHit, StarLineProjection,
};
use crate::tools::{ToolErrorBody, ToolErrorCode, ToolErrorEnvelope};

/// Fixed embedding dimensionality for the deterministic local skeleton embedder.
const SKELETON_EMBED_DIM: usize = 256;

/// Provisional result cap matching `sky.search.max_stars` (`SS-R10`).
const SKELETON_MAX_STARS: usize = 12;

/// Expected `format_version` in `observatory/sky.toml` (`OF-R14`, `BS-R12`).
const SUPPORTED_FORMAT_VERSION: u32 = 1;

/// Deterministic local hash embedder used only by the Layer `4.0` skeleton so
/// tests and local runs never depend on network access or Ollama (`4-Q1`).
#[derive(Debug, Default, Clone, Copy)]
pub struct SkeletonHashEmbedder;

impl SkeletonHashEmbedder {
    fn embed_text(text: &str) -> Vec<f32> {
        let mut accum = vec![0.0_f64; SKELETON_EMBED_DIM];
        let lower = text.to_lowercase();
        for token in lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|tok| !tok.is_empty())
        {
            let hash = fnv1a_64(token.as_bytes());
            let bucket = (hash as usize) % SKELETON_EMBED_DIM;
            let sign = if (hash >> 63) == 0 { 1.0_f64 } else { -1.0_f64 };
            accum[bucket] += sign;
        }
        let norm_sq: f64 = accum.iter().map(|v| v * v).sum();
        if norm_sq <= 0.0 || !norm_sq.is_finite() {
            return vec![0.0_f32; SKELETON_EMBED_DIM];
        }
        let norm = norm_sq.sqrt();
        accum.into_iter().map(|v| (v / norm) as f32).collect()
    }
}

impl EmbeddingProvider for SkeletonHashEmbedder {
    fn embed_batch(
        &mut self,
        inputs: &[String],
        _keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError> {
        Ok(inputs.iter().map(|input| Self::embed_text(input)).collect())
    }

    fn check_model_digest(&mut self) -> Result<String, IndexError> {
        Ok("skeleton-hash-v1".to_owned())
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn encode_binary_vector(values: &[f32]) -> Option<BinaryVector> {
    if values.len() != SKELETON_EMBED_DIM {
        return None;
    }
    let mut norm_sq = 0.0_f64;
    let mut bytes_le = Vec::with_capacity(values.len() * 4);
    for &v in values {
        if !v.is_finite() {
            return None;
        }
        norm_sq += f64::from(v) * f64::from(v);
        bytes_le.extend_from_slice(&v.to_le_bytes());
    }
    if norm_sq <= 0.0 || !norm_sq.is_finite() {
        return None;
    }
    Some(BinaryVector {
        dimension: values.len(),
        bytes_le,
    })
}

fn decode_binary_vector(vector: &BinaryVector) -> Option<Vec<f32>> {
    let (chunks, remainder) = vector.bytes_le.as_chunks::<4>();
    if vector.dimension == 0 || !remainder.is_empty() || chunks.len() != vector.dimension {
        return None;
    }
    let mut values = Vec::with_capacity(vector.dimension);
    for &arr in chunks {
        let val = f32::from_le_bytes(arr);
        if !val.is_finite() {
            return None;
        }
        values.push(val);
    }
    Some(values)
}

fn dot_product(a: &[f32], b: &[f32]) -> f64 {
    a.iter()
        .zip(b.iter())
        .map(|(&lhs, &rhs)| f64::from(lhs) * f64::from(rhs))
        .sum()
}

fn tool_error(code: ToolErrorCode, message: &str) -> ToolErrorEnvelope {
    ToolErrorEnvelope {
        error: ToolErrorBody {
            code,
            message: message.to_owned(),
        },
    }
}

/// Validates a `SearchRequest` under the Layer `4.0` skeleton rules:
/// non-empty batch, non-blank query strings, and `project` scope only.
pub fn skeleton_validate_request(req: &SearchRequest) -> Result<(), ToolErrorEnvelope> {
    if req.queries.is_empty() {
        return Err(tool_error(
            ToolErrorCode::InvalidQuery,
            "Invalid search query.",
        ));
    }
    for query in &req.queries {
        if let SearchQuery::Project { query: text } = query
            && text.trim().is_empty()
        {
            return Err(tool_error(
                ToolErrorCode::InvalidQuery,
                "Invalid search query.",
            ));
        }
    }
    for query in &req.queries {
        if !matches!(query, SearchQuery::Project { .. }) {
            return Err(tool_error(
                ToolErrorCode::TypeNotGranted,
                "Search type is not granted.",
            ));
        }
    }
    Ok(())
}

/// Returns the MCP `tools/list` descriptor for the Layer `4.0` skeleton `search` tool.
pub fn skeleton_search_tool_descriptor() -> Value {
    json!({
        "name": "search",
        "description": "Search the Ikore Sky (project scope only in the skeleton).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "queries": {
                    "type": "array",
                    "minItems": 1,
                    "items": {
                        "type": "object",
                        "properties": {
                            "type": { "const": "project" },
                            "query": { "type": "string", "minLength": 1 }
                        },
                        "required": ["type", "query"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["queries"],
            "additionalProperties": false
        }
    })
}

/// Formats a `SearchResponse` or `ToolErrorEnvelope` as an MCP `tools/call` result payload.
pub fn skeleton_tool_result(result: &Result<SearchResponse, ToolErrorEnvelope>) -> Value {
    let (text, is_error) = match result {
        Ok(response) => (
            serde_json::to_string(response).unwrap_or_else(|_| "{}".to_owned()),
            false,
        ),
        Err(err) => (
            serde_json::to_string(err).unwrap_or_else(|_| {
                r#"{"error":{"code":"invalid_query","message":"Invalid search query."}}"#.to_owned()
            }),
            true,
        ),
    };
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": is_error
    })
}

/// Runs the minimal `4.0` skeleton path over `checkout_root` and returns one
/// `QueryResultGroup` per query in `req`, with batch-wide Star deduplication.
pub fn skeleton_project_search(
    checkout_root: &Path,
    req: &SearchRequest,
) -> Result<Vec<QueryResultGroup>, ToolErrorEnvelope> {
    skeleton_validate_request(req)?;

    let observatory_dir = checkout_root.join("observatory");
    match read_manifest_state(&observatory_dir)? {
        ManifestState::Empty => {
            return Ok(empty_groups(req.queries.len()));
        }
        ManifestState::Valid => {}
    }

    let md_files = collect_observatory_markdown_files(checkout_root, &observatory_dir)?;
    let mut parsed_constellations = Vec::new();
    for (checkout_rel, observatory_rel, abs_path) in md_files {
        let Ok(raw) = fs::read_to_string(&abs_path) else {
            continue;
        };
        let normalized = raw.replace("\r\n", "\n");
        if let Some(constellation) =
            parse_constellation_minimal(&checkout_rel, &observatory_rel, &normalized)
        {
            parsed_constellations.push(constellation);
        }
    }

    let mut title_lookup: HashMap<String, ConstellationId> = HashMap::new();
    let mut path_lookup: HashMap<String, ConstellationId> = HashMap::new();
    for constellation in &parsed_constellations {
        title_lookup
            .entry(constellation.title.clone())
            .or_insert_with(|| constellation.id.clone());
        path_lookup
            .entry(constellation.observatory_rel.clone())
            .or_insert_with(|| constellation.id.clone());
        if let Some(stem) = constellation.observatory_rel.strip_suffix(".md") {
            path_lookup
                .entry(stem.to_owned())
                .or_insert_with(|| constellation.id.clone());
        }
    }

    let mut seen_star_ids: HashSet<String> = HashSet::new();
    let mut indexed_stars: Vec<IndexedSkeletonStar> = Vec::new();
    let mut embed_inputs: Vec<String> = Vec::new();

    for constellation in &parsed_constellations {
        for raw_star in &constellation.stars {
            if !seen_star_ids.insert(raw_star.id.0.clone()) {
                continue;
            }
            let lines: Vec<StarLineProjection> = raw_star
                .raw_lines
                .iter()
                .filter_map(|(line_type, target_raw)| {
                    resolve_line_target(target_raw, &title_lookup, &path_lookup).map(|target| {
                        StarLineProjection {
                            line_type: *line_type,
                            target,
                        }
                    })
                })
                .collect();

            let input =
                build_skeleton_star_input(&constellation.title, &raw_star.heading, &raw_star.text);
            embed_inputs.push(input);
            indexed_stars.push(IndexedSkeletonStar {
                id: raw_star.id.clone(),
                base: raw_star.base.clone(),
                kind: raw_star.kind,
                state: raw_star.state,
                constellation: constellation.checkout_rel.clone(),
                constellation_id: constellation.id.clone(),
                heading: raw_star.heading.clone(),
                text: raw_star.text.clone(),
                coordinates: raw_star.coordinates.clone(),
                also: raw_star.also.clone(),
                lines,
                vector: None,
            });
        }
    }

    let mut embedder = SkeletonHashEmbedder;
    let _digest = embedder.check_model_digest().map_err(|_| {
        tool_error(
            ToolErrorCode::IndexUnavailable,
            "The Sky index is not ready.",
        )
    })?;

    if !embed_inputs.is_empty() {
        let raw_vectors = embedder.embed_batch(&embed_inputs, "0").map_err(|_| {
            tool_error(
                ToolErrorCode::IndexUnavailable,
                "The Sky index is not ready.",
            )
        })?;
        for (star, raw_vec) in indexed_stars.iter_mut().zip(raw_vectors.iter()) {
            star.vector = encode_binary_vector(raw_vec);
        }
    }

    let query_texts: Vec<String> = req
        .queries
        .iter()
        .map(|q| match q {
            SearchQuery::Project { query } => query.trim().to_owned(),
            _ => String::new(),
        })
        .collect();
    let query_raw_vectors = embedder.embed_batch(&query_texts, "0").map_err(|_| {
        tool_error(
            ToolErrorCode::IndexUnavailable,
            "The Sky index is not ready.",
        )
    })?;

    let mut groups: Vec<QueryResultGroup> = Vec::with_capacity(req.queries.len());
    let mut first_seen: HashMap<StarId, (usize, usize)> = HashMap::new();

    for (query_index, q_raw) in query_raw_vectors.iter().enumerate() {
        let q_vec = encode_binary_vector(q_raw).and_then(|bin| decode_binary_vector(&bin));
        let mut candidates: Vec<(f64, usize)> = Vec::new();
        let mut below_threshold: usize = 0;

        if let Some(q_floats) = q_vec.as_deref() {
            for (star_idx, star) in indexed_stars.iter().enumerate() {
                let Some(bin) = star.vector.as_ref() else {
                    continue;
                };
                let Some(star_floats) = decode_binary_vector(bin) else {
                    continue;
                };
                let score = dot_product(q_floats, &star_floats);
                if score > 0.0 {
                    candidates.push((score, star_idx));
                } else {
                    below_threshold += 1;
                }
            }
        }

        candidates.sort_by(|(score_a, idx_a), (score_b, idx_b)| {
            score_b
                .total_cmp(score_a)
                .then_with(|| indexed_stars[*idx_a].id.cmp(&indexed_stars[*idx_b].id))
        });

        let truncated = candidates.len() > SKELETON_MAX_STARS;
        candidates.truncate(SKELETON_MAX_STARS);

        let mut stars = Vec::new();
        let mut shared_star_ids = Vec::new();

        for (score, star_idx) in candidates {
            let entry = &indexed_stars[star_idx];
            if let Some(&(first_group_idx, first_star_pos)) = first_seen.get(&entry.id) {
                shared_star_ids.push(entry.id.clone());
                groups[first_group_idx].stars[first_star_pos]
                    .also_found_by
                    .push(query_index);
            } else {
                let pos = stars.len();
                first_seen.insert(entry.id.clone(), (query_index, pos));
                stars.push(StarHit {
                    id: entry.id.clone(),
                    base: entry.base.clone(),
                    kind: entry.kind,
                    state: entry.state,
                    constellation: entry.constellation.clone(),
                    constellation_id: entry.constellation_id.clone(),
                    heading: entry.heading.clone(),
                    text: entry.text.clone(),
                    coordinates: entry.coordinates.clone(),
                    also: entry.also.clone(),
                    lines: entry.lines.clone(),
                    similarity: Some(score),
                    also_found_by: Vec::new(),
                });
            }
        }

        groups.push(QueryResultGroup {
            query_index,
            coverage: None,
            coverage_by_region: BTreeMap::new(),
            below_threshold,
            truncated,
            stars,
            shared_star_ids,
        });
    }

    Ok(groups)
}

/// Runs `skeleton_project_search` and frames/decodes the response through the
/// MCP `tools/call` payload used by [`crate::tools::run_layer_4_0_skeleton_e2e`].
pub(crate) fn run_skeleton_mcp_roundtrip(
    checkout_root: &Path,
    query: &str,
) -> Result<SearchResponse, ToolErrorEnvelope> {
    let request = SearchRequest {
        queries: vec![SearchQuery::Project {
            query: query.to_owned(),
        }],
    };
    let results = skeleton_project_search(checkout_root, &request)?;
    let response = SearchResponse {
        results,
        budget: SearchBudget { used: 1, limit: 1 },
        degraded: None,
        warning: None,
    };
    let mcp_payload = skeleton_tool_result(&Ok(response));
    let encoded = mcp_payload
        .get("content")
        .and_then(|c| c.get(0))
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(|| tool_error(ToolErrorCode::InvalidQuery, "Invalid search query."))?;
    serde_json::from_str::<SearchResponse>(encoded)
        .map_err(|_| tool_error(ToolErrorCode::InvalidQuery, "Invalid search query."))
}

fn empty_groups(count: usize) -> Vec<QueryResultGroup> {
    (0..count)
        .map(|query_index| QueryResultGroup {
            query_index,
            coverage: None,
            coverage_by_region: BTreeMap::new(),
            below_threshold: 0,
            truncated: false,
            stars: Vec::new(),
            shared_star_ids: Vec::new(),
        })
        .collect()
}

enum ManifestState {
    Empty,
    Valid,
}

fn read_manifest_state(observatory_dir: &Path) -> Result<ManifestState, ToolErrorEnvelope> {
    let meta = match fs::symlink_metadata(observatory_dir) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(ManifestState::Empty),
        Err(_) => {
            return Err(tool_error(
                ToolErrorCode::UnsupportedObservatoryFormat,
                "This Observatory format is not supported.",
            ));
        }
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(tool_error(
            ToolErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        ));
    }

    if !dir_contains_any_file(observatory_dir)? {
        return Ok(ManifestState::Empty);
    }

    let manifest_path = observatory_dir.join("sky.toml");
    let manifest_meta = fs::symlink_metadata(&manifest_path).map_err(|_| {
        tool_error(
            ToolErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        )
    })?;
    if manifest_meta.file_type().is_symlink() || !manifest_meta.is_file() {
        return Err(tool_error(
            ToolErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        ));
    }

    let content = fs::read_to_string(&manifest_path).map_err(|_| {
        tool_error(
            ToolErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        )
    })?;
    let version = parse_manifest_format_version(&content).ok_or_else(|| {
        tool_error(
            ToolErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        )
    })?;
    if version != SUPPORTED_FORMAT_VERSION {
        return Err(tool_error(
            ToolErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        ));
    }

    Ok(ManifestState::Valid)
}

fn dir_contains_any_file(dir: &Path) -> Result<bool, ToolErrorEnvelope> {
    let entries = fs::read_dir(dir).map_err(|_| {
        tool_error(
            ToolErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        )
    })?;
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            return Ok(true);
        }
        if meta.is_dir() && dir_contains_any_file(&path)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn parse_manifest_format_version(raw: &str) -> Option<u32> {
    let normalized = raw.replace("\r\n", "\n");
    let mut found: Option<u32> = None;
    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, rest)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() == "format_version" {
            if found.is_some() {
                return None;
            }
            let value_part = rest.split('#').next().map(str::trim)?;
            let version = value_part.parse::<u32>().ok()?;
            found = Some(version);
        }
    }
    found
}

fn collect_observatory_markdown_files(
    checkout_root: &Path,
    observatory_dir: &Path,
) -> Result<Vec<(String, String, std::path::PathBuf)>, ToolErrorEnvelope> {
    let mut files = Vec::new();
    walk_markdown_files(checkout_root, observatory_dir, observatory_dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

fn walk_markdown_files(
    checkout_root: &Path,
    observatory_dir: &Path,
    current_dir: &Path,
    out: &mut Vec<(String, String, std::path::PathBuf)>,
) -> Result<(), ToolErrorEnvelope> {
    let entries = fs::read_dir(current_dir).map_err(|_| {
        tool_error(
            ToolErrorCode::IndexUnavailable,
            "The Sky index is not ready.",
        )
    })?;
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if let Some(name) = path.file_name().and_then(OsStr::to_str)
                && name.starts_with('.')
            {
                continue;
            }
            walk_markdown_files(checkout_root, observatory_dir, &path, out)?;
        } else if meta.is_file() && path.extension() == Some(OsStr::new("md")) {
            let Ok(checkout_rel_path) = path.strip_prefix(checkout_root) else {
                continue;
            };
            let Ok(obs_rel_path) = path.strip_prefix(observatory_dir) else {
                continue;
            };
            out.push((
                normalize_rel_path(checkout_rel_path),
                normalize_rel_path(obs_rel_path),
                path,
            ));
        }
    }
    Ok(())
}

fn normalize_rel_path(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

struct ParsedConstellation {
    id: ConstellationId,
    title: String,
    checkout_rel: String,
    observatory_rel: String,
    stars: Vec<ParsedStar>,
}

struct ParsedStar {
    id: StarId,
    base: StarRevisionBase,
    kind: StarKind,
    state: StarState,
    heading: String,
    text: String,
    coordinates: Option<CoordinateProjection>,
    also: Vec<CoordinateProjection>,
    raw_lines: Vec<(LineType, String)>,
}

struct IndexedSkeletonStar {
    id: StarId,
    base: StarRevisionBase,
    kind: StarKind,
    state: StarState,
    constellation: String,
    constellation_id: ConstellationId,
    heading: String,
    text: String,
    coordinates: Option<CoordinateProjection>,
    also: Vec<CoordinateProjection>,
    lines: Vec<StarLineProjection>,
    vector: Option<BinaryVector>,
}

fn is_crockford_ulid(body: &str) -> bool {
    body.len() == 26
        && body.bytes().all(|b| {
            matches!(
                b,
                b'0'..=b'9' | b'A'..=b'H' | b'J'..=b'K' | b'M'..=b'N' | b'P'..=b'T' | b'V'..=b'Z'
            )
        })
}

fn is_valid_constellation_id(id: &str) -> bool {
    id.strip_prefix("con_").is_some_and(is_crockford_ulid)
}

fn is_valid_star_id(id: &str) -> bool {
    id.strip_prefix("star_").is_some_and(is_crockford_ulid)
}

fn parse_constellation_minimal(
    checkout_rel: &str,
    observatory_rel: &str,
    content: &str,
) -> Option<ParsedConstellation> {
    let rest = content.strip_prefix("---\n")?;
    let (frontmatter, body) = if let Some(idx) = rest.find("\n---\n") {
        (&rest[..idx], &rest[idx + 5..])
    } else {
        let fm = rest.strip_suffix("\n---")?;
        (fm, "")
    };

    let mut fields: HashMap<String, String> = HashMap::new();
    for line in frontmatter.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (key, val) = trimmed.split_once(':')?;
        let key = key.trim().to_owned();
        if fields.contains_key(&key) {
            return None;
        }
        let val = unquote_yaml_scalar(val.trim());
        fields.insert(key, val);
    }

    let id_str = fields.get("id")?;
    if !is_valid_constellation_id(id_str) {
        return None;
    }
    let type_str = fields.get("type")?;
    let _constellation_type: ConstellationType =
        serde_json::from_value(Value::String(type_str.clone())).ok()?;
    let title = fields.get("title")?.trim().to_owned();
    if title.is_empty() {
        return None;
    }

    let constellation_id = ConstellationId(id_str.clone());
    let stars = parse_stars_from_body(&constellation_id, body);

    Some(ParsedConstellation {
        id: constellation_id,
        title,
        checkout_rel: checkout_rel.to_owned(),
        observatory_rel: observatory_rel.to_owned(),
        stars,
    })
}

fn unquote_yaml_scalar(raw: &str) -> String {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        raw[1..raw.len() - 1].to_owned()
    } else {
        raw.to_owned()
    }
}

fn parse_stars_from_body(constellation_id: &ConstellationId, body: &str) -> Vec<ParsedStar> {
    let lines: Vec<&str> = body.lines().collect();
    let mut heading_stack: Vec<(usize, String)> = Vec::new();
    let mut stars = Vec::new();
    let mut idx = 0;

    while idx < lines.len() {
        let line = lines[idx];
        if let Some((level, title)) = parse_heading_line(line) {
            while heading_stack
                .last()
                .is_some_and(|(existing_level, _)| *existing_level >= level)
            {
                heading_stack.pop();
            }
            heading_stack.push((level, title));
            idx += 1;
            continue;
        }

        if line.starts_with("> [!star]") {
            let start = idx;
            idx += 1;
            while idx < lines.len() && lines[idx].starts_with('>') {
                idx += 1;
            }
            let in_human_notes = heading_stack
                .first()
                .is_some_and(|(lvl, title)| *lvl == 2 && title == "Human notes");
            if in_human_notes || heading_stack.is_empty() {
                continue;
            }
            let heading_path: Vec<&str> = heading_stack
                .iter()
                .map(|(_, title)| title.as_str())
                .collect();
            if let Some(star) =
                parse_star_callout(constellation_id, &heading_path, &lines[start..idx])
            {
                stars.push(star);
            }
            continue;
        }

        idx += 1;
    }

    stars
}

fn parse_heading_line(line: &str) -> Option<(usize, String)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if hashes < 2 {
        return None;
    }
    if line.as_bytes().get(hashes) != Some(&b' ') {
        return None;
    }
    let title = line[hashes + 1..].trim();
    if title.is_empty() {
        return None;
    }
    Some((hashes, title.to_owned()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CalloutPhase {
    Prose,
    AfterPrimary,
    Lines,
}

enum ParsedPrimaryCoordinate {
    None,
    Pending,
    Concrete(CoordinateProjection),
}

fn parse_star_callout(
    constellation_id: &ConstellationId,
    heading_path: &[&str],
    callout_lines: &[&str],
) -> Option<ParsedStar> {
    let header_raw = callout_lines.first()?.strip_prefix("> [!star]")?.trim();
    let (id_raw, kind_raw) = header_raw.split_once(" \u{00b7} ")?;
    let id_str = id_raw.trim();
    let kind_str = kind_raw.trim();
    if id_str.contains(char::is_whitespace) || kind_str.contains(char::is_whitespace) {
        return None;
    }
    if !is_valid_star_id(id_str) {
        return None;
    }
    let kind: StarKind = serde_json::from_value(Value::String(kind_str.to_owned())).ok()?;

    let mut phase = CalloutPhase::Prose;
    let mut prose_parts: Vec<&str> = Vec::new();
    let mut primary = ParsedPrimaryCoordinate::None;
    let mut also: Vec<CoordinateProjection> = Vec::new();
    let mut raw_lines: Vec<(LineType, String)> = Vec::new();

    for &raw_line in callout_lines.iter().skip(1) {
        let stripped = raw_line
            .strip_prefix("> ")
            .or_else(|| raw_line.strip_prefix('>'))?;
        let trimmed = stripped.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("coordinates:") {
            if phase != CalloutPhase::Prose {
                return None;
            }
            let rest = rest.trim();
            if rest == "pending" {
                primary = ParsedPrimaryCoordinate::Pending;
            } else {
                let proj = parse_coordinate_tail(rest)?;
                primary = ParsedPrimaryCoordinate::Concrete(proj);
            }
            phase = CalloutPhase::AfterPrimary;
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("also:") {
            if phase != CalloutPhase::AfterPrimary
                || !matches!(primary, ParsedPrimaryCoordinate::Concrete(_))
            {
                return None;
            }
            let proj = parse_coordinate_tail(rest.trim())?;
            also.push(proj);
            continue;
        }

        if let Some((line_type, target)) = parse_star_line_directive(trimmed) {
            raw_lines.push((line_type, target));
            phase = CalloutPhase::Lines;
            continue;
        }

        if phase != CalloutPhase::Prose {
            return None;
        }
        prose_parts.push(trimmed);
    }

    let text = prose_parts.join(" ").trim().to_owned();
    if text.is_empty() {
        return None;
    }

    let (state, coordinates) = match primary {
        ParsedPrimaryCoordinate::None => (StarState::Verified, None),
        ParsedPrimaryCoordinate::Pending => (StarState::Pending, None),
        ParsedPrimaryCoordinate::Concrete(proj) => (StarState::Unverified, Some(proj)),
    };

    let heading = (*heading_path.last()?).to_owned();
    let base = compute_star_base(callout_lines, constellation_id, heading_path);

    Some(ParsedStar {
        id: StarId(id_str.to_owned()),
        base,
        kind,
        state,
        heading,
        text,
        coordinates,
        also,
        raw_lines,
    })
}

fn parse_coordinate_tail(tail: &str) -> Option<CoordinateProjection> {
    let (path, rest) = take_code_span(tail)?;
    if path.trim().is_empty() {
        return None;
    }
    let rest = rest.strip_prefix(" \u{00b7} ")?;
    let (symbol, after_symbol) = if let Some(sym_rest) = rest.strip_prefix("symbol: ") {
        let (sym, rem) = take_code_span(sym_rest)?;
        if sym.trim().is_empty() {
            return None;
        }
        let rem = rem.strip_prefix(" \u{00b7} ")?;
        (Some(sym), rem)
    } else {
        (None, rest)
    };
    let fp_rest = after_symbol.strip_prefix("fp: ")?;
    let (fp, trailing) = take_code_span(fp_rest)?;
    if fp.is_empty() || !trailing.trim().is_empty() {
        return None;
    }
    // `fp` is validated as a well-formed code span and intentionally dropped before projection.
    Some(CoordinateProjection {
        path,
        symbol,
        line: None,
        state: CoordinateState::Unverified,
    })
}

fn take_code_span(input: &str) -> Option<(String, &str)> {
    let ticks = input.bytes().take_while(|&b| b == b'`').count();
    if ticks == 0 {
        return None;
    }
    let after_open = &input[ticks..];
    let bytes = after_open.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            if i - start == ticks {
                let inner = &after_open[..start];
                let remainder = &after_open[i..];
                return Some((inner.to_owned(), remainder));
            }
        } else {
            i += 1;
        }
    }
    None
}

fn parse_star_line_directive(trimmed: &str) -> Option<(LineType, String)> {
    let (lhs, rhs) = trimmed.split_once("::")?;
    let type_str = lhs.trim();
    let line_type: LineType = serde_json::from_value(Value::String(type_str.to_owned())).ok()?;
    let target_body = rhs.trim().strip_prefix("[[")?.strip_suffix("]]")?.trim();
    if target_body.is_empty() {
        return None;
    }
    Some((line_type, target_body.to_owned()))
}

fn resolve_line_target(
    target_raw: &str,
    title_lookup: &HashMap<String, ConstellationId>,
    path_lookup: &HashMap<String, ConstellationId>,
) -> Option<ConstellationId> {
    if let Some(id) = title_lookup.get(target_raw) {
        return Some(id.clone());
    }
    let normalized = target_raw.replace('\\', "/");
    let trimmed = normalized
        .strip_prefix("observatory/")
        .unwrap_or(&normalized);
    path_lookup.get(trimmed).cloned()
}

fn compute_star_base(
    callout_lines: &[&str],
    constellation_id: &ConstellationId,
    heading_path: &[&str],
) -> StarRevisionBase {
    let callout_joined = callout_lines.join("\n");
    let headings_joined = heading_path.join("\0");
    let mut hasher = Sha256::new();
    hasher.update(callout_joined.as_bytes());
    hasher.update(b"\0");
    hasher.update(constellation_id.0.as_bytes());
    hasher.update(b"\0");
    hasher.update(headings_joined.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    StarRevisionBase(hex)
}

fn build_skeleton_star_input(title: &str, heading: &str, text: &str) -> String {
    [title.trim(), heading.trim(), text.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::Path;

    use tempfile::tempdir;

    use super::{
        SKELETON_EMBED_DIM, SkeletonHashEmbedder, decode_binary_vector, encode_binary_vector,
        skeleton_project_search, skeleton_search_tool_descriptor, skeleton_tool_result,
        skeleton_validate_request,
    };
    use crate::coordinates::{CoordinateState, StarState};
    use crate::index::EmbeddingProvider;
    use crate::search::{SearchQuery, SearchRequest, SearchResponse};
    use crate::tools::{ToolErrorCode, run_layer_4_0_skeleton_e2e};

    fn write_file(root: &Path, rel: &str, contents: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&path, contents).expect("write fixture file");
    }

    fn seed_minimal_observatory(root: &Path, star_id: &str, star_text: &str) {
        write_file(root, "observatory/sky.toml", "format_version = 1\n");
        let order_md = format!(
            "---\n\
             type: component\n\
             id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A\n\
             title: Order billing\n\
             region: src/billing\n\
             ---\n\
             ## Purpose\n\n\
             Order billing calculates totals.\n\n\
             ## Stars\n\n\
             > [!star] {star_id} \u{00b7} behavior\n\
             > {star_text}\n\
             > coordinates: `src/billing/order.py` \u{00b7} symbol: `billing.order.Order.total` \u{00b7} fp: `SECRET_FP_SENTINEL_12345`\n\
             > affects:: [[Billing decisions]]\n\n\
             ## Human notes\n\n\
             > [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R9Y \u{00b7} behavior\n\
             > Shipping cited inside human notes must be ignored.\n"
        );
        write_file(root, "observatory/billing/order.md", &order_md);
        write_file(
            root,
            "observatory/billing/decisions.md",
            "---\n\
             type: decision\n\
             id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0D\n\
             title: Billing decisions\n\
             region: src/billing\n\
             ---\n\
             ## Context\n\n\
             Rounding context.\n\n\
             ## Decision\n\n\
             > [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0E \u{00b7} decision\n\
             > Billing stores all monetary amounts as integer minor units.\n\n\
             ## Consequences\n\n\
             Integer cents everywhere.\n",
        );
    }

    fn list_tree(root: &Path) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).expect("read dir") {
                let entry = entry.expect("dir entry");
                let path = entry.path();
                let rel = path
                    .strip_prefix(root)
                    .expect("strip prefix")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel);
                if path.is_dir() {
                    stack.push(path);
                }
            }
        }
        out
    }

    #[test]
    fn skeleton_reflects_modified_star_id_and_text_from_disk() {
        let dir = tempdir().expect("tempdir");
        seed_minimal_observatory(
            dir.path(),
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
            "Shipping is added to the item subtotal.",
        );
        let first = run_layer_4_0_skeleton_e2e(dir.path(), "how shipping is added")
            .expect("first skeleton search");
        let first_star = &first.results[0].stars[0];
        assert_eq!(first_star.id.0, "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B");
        assert_eq!(first_star.text, "Shipping is added to the item subtotal.");
        assert_eq!(first_star.state, StarState::Unverified);
        assert_eq!(
            first_star
                .coordinates
                .as_ref()
                .expect("primary coordinate")
                .state,
            CoordinateState::Unverified
        );
        assert_eq!(first_star.lines.len(), 1);
        assert_eq!(
            first_star.lines[0].target.0,
            "con_01JDXK3M9Q7Z4V8B2N6C5T1R0D"
        );

        seed_minimal_observatory(
            dir.path(),
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0Q",
            "Shipping is added after tax.",
        );
        let second = run_layer_4_0_skeleton_e2e(dir.path(), "how shipping is added")
            .expect("second skeleton search");
        let second_star = &second.results[0].stars[0];
        assert_eq!(second_star.id.0, "star_01JDXK3M9Q7Z4V8B2N6C5T1R0Q");
        assert_eq!(second_star.text, "Shipping is added after tax.");
        assert!(
            second.results[0]
                .stars
                .iter()
                .all(|s| s.id.0 != "star_01JDXK3M9Q7Z4V8B2N6C5T1R9Y"),
            "human notes callout must stay out of index"
        );
    }

    #[test]
    fn skeleton_omits_deleted_star_from_results() {
        let dir = tempdir().expect("tempdir");
        seed_minimal_observatory(
            dir.path(),
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
            "Shipping is added to the item subtotal.",
        );
        write_file(
            dir.path(),
            "observatory/billing/order.md",
            "---\n\
             type: component\n\
             id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A\n\
             title: Order billing\n\
             region: src/billing\n\
             ---\n\
             ## Purpose\n\n\
             Order billing calculates totals.\n\n\
             ## Stars\n",
        );
        let resp = run_layer_4_0_skeleton_e2e(dir.path(), "how shipping is added")
            .expect("search after deletion");
        assert!(
            resp.results[0]
                .stars
                .iter()
                .all(|s| s.id.0 != "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B")
        );
    }

    #[test]
    fn skeleton_rejects_unsupported_manifest_version() {
        let dir = tempdir().expect("tempdir");
        seed_minimal_observatory(
            dir.path(),
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
            "Shipping is added to the item subtotal.",
        );
        write_file(dir.path(), "observatory/sky.toml", "format_version = 2\n");
        let err = run_layer_4_0_skeleton_e2e(dir.path(), "how shipping is added")
            .expect_err("version 2 must fail");
        assert_eq!(err.error.code, ToolErrorCode::UnsupportedObservatoryFormat);
        assert_eq!(
            err.error.message,
            "This Observatory format is not supported."
        );
    }

    #[test]
    fn skeleton_returns_empty_group_when_observatory_missing() {
        let dir = tempdir().expect("tempdir");
        let resp = run_layer_4_0_skeleton_e2e(dir.path(), "how shipping is added")
            .expect("missing observatory returns empty sky");
        assert_eq!(resp.results.len(), 1);
        assert!(resp.results[0].stars.is_empty());
        assert!(resp.results[0].shared_star_ids.is_empty());
        assert_eq!(resp.results[0].coverage, None);
    }

    #[test]
    fn skeleton_never_leaks_fp_in_serialized_response() {
        let dir = tempdir().expect("tempdir");
        seed_minimal_observatory(
            dir.path(),
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
            "Shipping is added to the item subtotal.",
        );
        let resp = run_layer_4_0_skeleton_e2e(dir.path(), "how shipping is added")
            .expect("search response");
        let serialized = serde_json::to_string(&resp).expect("serialize response");
        assert!(!serialized.contains("SECRET_FP_SENTINEL_12345"));
        assert!(!serialized.contains("\"fp\""));
    }

    #[test]
    fn skeleton_recomputes_base_when_callout_changes() {
        let dir = tempdir().expect("tempdir");
        seed_minimal_observatory(
            dir.path(),
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
            "Shipping is added to the item subtotal.",
        );
        let first = run_layer_4_0_skeleton_e2e(dir.path(), "shipping").expect("first");
        let base_a = first.results[0].stars[0].base.0.clone();
        assert_eq!(base_a.len(), 64);

        seed_minimal_observatory(
            dir.path(),
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
            "Shipping is added to the discounted item subtotal.",
        );
        let second = run_layer_4_0_skeleton_e2e(dir.path(), "shipping").expect("second");
        let base_b = second.results[0].stars[0].base.0.clone();
        assert_ne!(base_a, base_b);
    }

    #[test]
    fn skeleton_validates_empty_batch_and_rejects_ungranted_query_types() {
        let empty = SearchRequest {
            queries: Vec::new(),
        };
        let err = skeleton_validate_request(&empty).expect_err("empty batch");
        assert_eq!(err.error.code, ToolErrorCode::InvalidQuery);

        let blank = SearchRequest {
            queries: vec![SearchQuery::Project {
                query: "   ".to_owned(),
            }],
        };
        let err = skeleton_validate_request(&blank).expect_err("blank query");
        assert_eq!(err.error.code, ToolErrorCode::InvalidQuery);

        let path_req = SearchRequest {
            queries: vec![SearchQuery::Path {
                path: "src/billing".to_owned(),
            }],
        };
        let err = skeleton_validate_request(&path_req).expect_err("path not granted");
        assert_eq!(err.error.code, ToolErrorCode::TypeNotGranted);
    }

    #[test]
    fn skeleton_binary_vector_round_trips_exact_f32_bytes() {
        let mut embedder = SkeletonHashEmbedder;
        let vecs = embedder
            .embed_batch(&["shipping subtotal order".to_owned()], "0")
            .expect("embed");
        assert_eq!(vecs.len(), 1);
        assert_eq!(vecs[0].len(), SKELETON_EMBED_DIM);
        let binary = encode_binary_vector(&vecs[0]).expect("encode binary vector");
        assert_eq!(binary.bytes_le.len(), SKELETON_EMBED_DIM * 4);
        let decoded = decode_binary_vector(&binary).expect("decode binary vector");
        assert_eq!(decoded, vecs[0]);
    }

    #[test]
    fn skeleton_does_not_write_any_file_to_checkout() {
        let dir = tempdir().expect("tempdir");
        seed_minimal_observatory(
            dir.path(),
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
            "Shipping is added to the item subtotal.",
        );
        let before = list_tree(dir.path());
        let _ = run_layer_4_0_skeleton_e2e(dir.path(), "how shipping is added")
            .expect("skeleton search");
        let after = list_tree(dir.path());
        assert_eq!(before, after);
    }

    #[test]
    fn skeleton_deduplicates_stars_across_batch_queries_and_frames_mcp_result() {
        let dir = tempdir().expect("tempdir");
        seed_minimal_observatory(
            dir.path(),
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
            "Shipping is added to the item subtotal.",
        );
        let req = SearchRequest {
            queries: vec![
                SearchQuery::Project {
                    query: "shipping subtotal".to_owned(),
                },
                SearchQuery::Project {
                    query: "shipping added".to_owned(),
                },
            ],
        };
        let groups = skeleton_project_search(dir.path(), &req).expect("batch search");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].stars[0].id.0, "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B");
        assert_eq!(groups[0].stars[0].also_found_by, vec![1]);
        assert!(groups[1].stars.is_empty());
        assert_eq!(
            groups[1].shared_star_ids[0].0,
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B"
        );

        let desc = skeleton_search_tool_descriptor();
        assert_eq!(desc["name"], "search");

        let resp = run_layer_4_0_skeleton_e2e(dir.path(), "shipping").expect("e2e");
        let framed = skeleton_tool_result(&Ok(resp.clone()));
        assert_eq!(framed["isError"], false);
        let decoded: SearchResponse =
            serde_json::from_str(framed["content"][0]["text"].as_str().expect("text"))
                .expect("decode");
        assert_eq!(decoded, resp);
    }
}
