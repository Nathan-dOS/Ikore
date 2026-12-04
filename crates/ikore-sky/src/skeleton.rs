//! Provisional Layer `4.0` walking-skeleton implementation inside `ikore-sky`.
//!
//! Uses the Layer `4a` Observatory loader and validator (`load_observatory_snapshot`)
//! and keeps only the provisional in-memory binary vector index, deterministic hash
//! embedder, `project` search ranking, and MCP tool framing until slices `4c`–`4e`
//! replace them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde_json::{Value, json};

use crate::coordinates::{CoordinateSpec, CoordinateState, StarState};
use crate::index::{BinaryVector, EmbeddingProvider, IndexError};
use crate::observatory::{
    ConstellationId, ObservatoryErrorCode, StarId, StarKind, StarRevisionBase,
    load_observatory_snapshot,
};
use crate::search::{
    CoordinateProjection, QueryResultGroup, ResultOrigin, SearchBudget, SearchQuery, SearchRequest,
    SearchResponse, StarHit, StarLineProjection,
};
use crate::tools::{ToolErrorBody, ToolErrorCode, ToolErrorEnvelope};

/// Fixed embedding dimensionality for the deterministic local skeleton embedder.
const SKELETON_EMBED_DIM: usize = 256;

/// Provisional result cap matching `sky.search.max_stars` (`SS-R10`).
const SKELETON_MAX_STARS: usize = 12;

/// Project identifier reported as the `origin` of skeleton hits.
///
/// Temporary: the skeleton does not know the executor project. Slice `4e` removes the skeleton
/// together with this constant and reports the real project of each source (`4-Q41`).
const SKELETON_PROJECT_ORIGIN: &str = "skeleton";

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

/// Runs the minimal `4.0` skeleton path over `checkout_root` using the Layer `4a`
/// Observatory snapshot loader/validator and returns one `QueryResultGroup` per query
/// in `req`, with batch-wide Star deduplication.
pub fn skeleton_project_search(
    checkout_root: &Path,
    req: &SearchRequest,
) -> Result<Vec<QueryResultGroup>, ToolErrorEnvelope> {
    skeleton_validate_request(req)?;

    let snapshot = load_observatory_snapshot(checkout_root).map_err(|err| match err.code {
        ObservatoryErrorCode::UnsupportedObservatoryFormat => tool_error(
            ToolErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        ),
        _ => tool_error(
            ToolErrorCode::IndexUnavailable,
            "The Sky index is not ready.",
        ),
    })?;
    if snapshot.manifest.is_none() {
        return Ok(empty_groups(req.queries.len()));
    }

    let mut seen_star_ids: HashSet<String> = HashSet::new();
    let mut indexed_stars: Vec<IndexedSkeletonStar> = Vec::new();
    let mut embed_inputs: Vec<String> = Vec::new();

    for constellation in &snapshot.constellations {
        let checkout_rel = format!("observatory/{}", constellation.relative_path);
        for star in &constellation.stars {
            if !seen_star_ids.insert(star.id.0.clone()) {
                continue;
            }
            let heading = star
                .heading
                .rsplit('\0')
                .next()
                .unwrap_or(&star.heading)
                .to_owned();
            let (state, coordinates) = match &star.primary_coordinate {
                None => (StarState::Verified, None),
                Some(CoordinateSpec::Pending) => (StarState::Pending, None),
                Some(CoordinateSpec::Concrete { path, symbol, .. }) => (
                    StarState::Unverified,
                    Some(CoordinateProjection {
                        path: path.clone(),
                        symbol: symbol.clone(),
                        line: None,
                        state: CoordinateState::Unverified,
                    }),
                ),
            };
            let also: Vec<CoordinateProjection> = star
                .also
                .iter()
                .filter_map(|spec| match spec {
                    CoordinateSpec::Concrete { path, symbol, .. } => Some(CoordinateProjection {
                        path: path.clone(),
                        symbol: symbol.clone(),
                        line: None,
                        state: CoordinateState::Unverified,
                    }),
                    CoordinateSpec::Pending => None,
                })
                .collect();
            let lines: Vec<StarLineProjection> = star
                .lines
                .iter()
                .filter_map(|line| {
                    line.target_constellation
                        .as_ref()
                        .map(|target| StarLineProjection {
                            line_type: line.line_type,
                            target: target.clone(),
                        })
                })
                .collect();

            let input = build_skeleton_star_input(&constellation.title, &heading, &star.text);
            embed_inputs.push(input);
            indexed_stars.push(IndexedSkeletonStar {
                id: star.id.clone(),
                base: star.base.clone(),
                kind: star.kind,
                state,
                constellation: checkout_rel.clone(),
                constellation_id: constellation.id.clone(),
                heading,
                text: star.text.clone(),
                coordinates,
                also,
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
                    origin: ResultOrigin::project(SKELETON_PROJECT_ORIGIN),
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
             > affects:: [[billing/decisions]]\n\n\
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

    #[test]
    fn skeleton_enforces_4a_validator_rejecting_missing_sections_and_non_english() {
        let missing_sec_dir = tempdir().expect("tempdir");
        write_file(
            missing_sec_dir.path(),
            "observatory/sky.toml",
            "format_version = 1\n",
        );
        write_file(
            missing_sec_dir.path(),
            "observatory/billing/order.md",
            "---\n\
             type: component\n\
             id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A\n\
             title: Order billing\n\
             ---\n\
             ## Stars\n\n\
             > [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B \u{00b7} behavior\n\
             > Shipping is included.\n\
             > coordinates: pending\n",
        );
        let missing_err = run_layer_4_0_skeleton_e2e(missing_sec_dir.path(), "shipping")
            .expect_err("missing required Purpose section must be rejected by 4a validator");
        assert_eq!(missing_err.error.code, ToolErrorCode::IndexUnavailable);

        let pt_dir = tempdir().expect("tempdir");
        seed_minimal_observatory(
            pt_dir.path(),
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
            "Os pedidos do projeto incluem frete.",
        );
        let pt_err = run_layer_4_0_skeleton_e2e(pt_dir.path(), "pedidos")
            .expect_err("non-English Star prose must be rejected by 4a validator");
        assert_eq!(pt_err.error.code, ToolErrorCode::IndexUnavailable);
    }
}
