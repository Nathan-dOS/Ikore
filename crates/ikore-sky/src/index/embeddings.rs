use std::collections::{BTreeMap, HashMap, VecDeque};

use ikore_text_policy::lower_hex;
use sha2::{Digest, Sha256};

use crate::observatory::{
    Constellation, ObservatoryError, ObservatoryErrorCode, Star, check_no_secrets,
    clean_embedding_text, embedding_markdown_text,
};

use super::{
    BinaryVector, EmbeddingModelPin, EmbeddingPrefixes, EmbeddingProjection, EmbeddingProvider,
    EmbeddingQueueLane, EmbeddingSchedulerReport, IndexError, IndexErrorCode,
    ScheduledEmbeddingJob,
};

const QUERY_PREFIX: &str = "search_query: ";
const DOCUMENT_PREFIX: &str = "search_document: ";
const SPECIAL_TOKEN_RESERVE: usize = 2;
pub(super) const EMBEDDING_KEEP_ALIVE: &str = "30m";
pub(super) const BACKGROUND_BATCH_LIMIT: usize = 16;

/// Returns the exact Nomic prefixes ratified in decision 2-Q2.
pub fn ratified_embedding_prefixes() -> EmbeddingPrefixes {
    EmbeddingPrefixes {
        query: QUERY_PREFIX.to_owned(),
        document: DOCUMENT_PREFIX.to_owned(),
    }
}

/// Returns the default model pinned by the Sky embedding contract.
pub fn pinned_embedding_model() -> EmbeddingModelPin {
    EmbeddingModelPin {
        tag: "nomic-embed-text:137m-v1.5-fp16".to_owned(),
        manifest_sha256: "0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f"
            .to_owned(),
        dimension: 768,
        max_context_tokens: 2048,
    }
}

/// Prefixes an already sanitized query for Nomic.
pub fn build_query_embedding_input(sanitized_query: &str) -> String {
    format!("{QUERY_PREFIX}{sanitized_query}")
}

/// Applies the ratified Nomic document prefix to a whole projection or chunk.
pub fn build_document_embedding_input(content: &str) -> String {
    format!("{DOCUMENT_PREFIX}{content}")
}

/// Projects the headings and explanatory text available in a parsed Constellation.
pub fn build_constellation_embedding_input(
    constellation: &Constellation,
    project_id: &str,
    model_pin: &EmbeddingModelPin,
    sanitization_policy_version: &str,
) -> Result<Option<EmbeddingProjection>, IndexError> {
    check_no_secrets(&constellation.title).map_err(projection_error)?;
    let mut sections: BTreeMap<&str, Vec<&Star>> = BTreeMap::new();
    for star in &constellation.stars {
        check_projected_star_fields(star)?;
        let heading = star
            .heading
            .split('\0')
            .find(|heading| {
                constellation
                    .headings
                    .iter()
                    .any(|section| section.as_str() == *heading)
            })
            .unwrap_or("");
        sections.entry(heading).or_default().push(star);
    }

    let mut lines = Vec::new();
    for star in sections.remove("").into_iter().flatten() {
        let immediate_heading = star.heading.rsplit('\0').next().unwrap_or_default();
        if immediate_heading != constellation.title && immediate_heading != "Human notes" {
            lines.push(clean_embedding_text(immediate_heading));
        }
        lines.push(clean_embedding_text(&star.text));
    }
    for heading in &constellation.headings {
        if heading == "Human notes" {
            continue;
        }
        lines.push(clean_embedding_text(heading));
        if let Some(stars) = sections.remove(heading.as_str()) {
            for star in stars {
                let immediate_heading = star.heading.rsplit('\0').next().unwrap_or_default();
                if immediate_heading != heading && immediate_heading != constellation.title {
                    lines.push(clean_embedding_text(immediate_heading));
                }
                lines.push(clean_embedding_text(&star.text));
            }
        }
    }

    optional_projection(
        join_nonempty(&lines),
        project_id,
        model_pin,
        sanitization_policy_version,
    )
}

/// Builds a projection from the exact UTF-8 bytes read for an Observatory snapshot.
pub fn build_constellation_embedding_input_from_markdown(
    markdown: &str,
    project_id: &str,
    model_pin: &EmbeddingModelPin,
    sanitization_policy_version: &str,
) -> Result<Option<EmbeddingProjection>, IndexError> {
    let text = embedding_markdown_text(markdown).map_err(projection_error)?;
    optional_projection(text, project_id, model_pin, sanitization_policy_version)
}

/// Projects the clean title, immediate heading and explanatory text for a Star.
pub fn build_star_embedding_input(
    constellation_title: &str,
    star: &Star,
    project_id: &str,
    model_pin: &EmbeddingModelPin,
    sanitization_policy_version: &str,
) -> Result<EmbeddingProjection, IndexError> {
    let (title, heading, text) = clean_star_fields(constellation_title, star)?;
    projection(
        join_nonempty(&[title, heading, text]),
        project_id,
        model_pin,
        sanitization_policy_version,
    )
}

pub(super) fn clean_star_fields(
    constellation_title: &str,
    star: &Star,
) -> Result<(String, String, String), IndexError> {
    check_projected_star_fields(star)?;
    check_no_secrets(constellation_title).map_err(projection_error)?;
    let heading = star.heading.rsplit('\0').next().unwrap_or_default();
    Ok((
        clean_embedding_text(constellation_title),
        clean_embedding_text(heading),
        clean_embedding_text(&star.text),
    ))
}

/// Fails closed on protected content in the Star fields that can reach an embedding.
/// The fingerprint, Coordinates and Lines never reach one (`CO-R11`); `FpSecret` guards
/// them when Coordinates are validated and resolved.
fn check_projected_star_fields(star: &Star) -> Result<(), IndexError> {
    check_no_secrets(&star.heading).map_err(projection_error)?;
    check_no_secrets(&star.text).map_err(projection_error)
}

fn optional_projection(
    text: String,
    project_id: &str,
    model_pin: &EmbeddingModelPin,
    policy_version: &str,
) -> Result<Option<EmbeddingProjection>, IndexError> {
    if text.is_empty() {
        return Ok(None);
    }
    projection(text, project_id, model_pin, policy_version).map(Some)
}

pub(super) fn projection(
    normalized_text: String,
    project_id: &str,
    model_pin: &EmbeddingModelPin,
    policy_version: &str,
) -> Result<EmbeddingProjection, IndexError> {
    check_no_secrets(&normalized_text).map_err(projection_error)?;
    let prefixed_text = build_document_embedding_input(&normalized_text);
    let cache_identity = [
        project_id,
        &model_pin.tag,
        &model_pin.manifest_sha256,
        policy_version,
        &prefixed_text,
    ]
    .join("\0");
    Ok(EmbeddingProjection {
        normalized_text,
        prefixed_text,
        cache_key_sha256: lower_hex(&Sha256::digest(cache_identity.as_bytes())),
    })
}

fn join_nonempty(lines: &[String]) -> String {
    lines
        .iter()
        .map(String::as_str)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn projection_error(error: ObservatoryError) -> IndexError {
    let code = match error.code {
        ObservatoryErrorCode::StarSecret => IndexErrorCode::StarSecret,
        ObservatoryErrorCode::SanitizationFailed => IndexErrorCode::SanitizationFailed,
        _ => IndexErrorCode::IndexUnavailable,
    };
    IndexError {
        code,
        message: error.message,
    }
}

/// Rejects an observed model manifest digest that differs from the pinned one.
pub fn verify_model_digest(
    pin: &EmbeddingModelPin,
    observed_sha256: &str,
) -> Result<(), IndexError> {
    if pin.manifest_sha256 == observed_sha256 {
        Ok(())
    } else {
        Err(IndexError {
            code: IndexErrorCode::ModelDigestMismatch,
            message: "The local embedding model manifest changed.".to_owned(),
        })
    }
}

/// Splits document content at a conservative token upper bound. The returned
/// slices omit the prefix and concatenate to the original nonempty input.
pub fn split_document_chunks<'a>(
    content: &'a str,
    model_pin: &EmbeddingModelPin,
) -> Result<Vec<&'a str>, IndexError> {
    if content.trim().is_empty() {
        return Ok(Vec::new());
    }
    let budget = model_pin
        .max_context_tokens
        .checked_sub(DOCUMENT_PREFIX.len() + SPECIAL_TOKEN_RESERVE)
        .filter(|budget| *budget > 0)
        .ok_or_else(context_limit_error)?;
    let mut chunks = Vec::new();
    let mut remaining = content;
    while !remaining.is_empty() {
        let end = chunk_boundary(remaining, budget)?;
        let (chunk, rest) = remaining.split_at(end);
        chunks.push(chunk);
        remaining = rest;
    }
    Ok(chunks)
}

fn scalar_units(scalar: char) -> usize {
    if scalar.is_ascii() {
        // Byte-level BPE and BERT WordPiece consume at least one input byte per
        // token. ASCII normalization cannot expand a scalar.
        1
    } else {
        // Compatibility normalization expands a scalar to at most 18 scalars
        // for the Unicode data used by the pinned tokenizer. A scalar occupies
        // at most four UTF-8 bytes, including after simple BERT lowercasing.
        // https://www.unicode.org/faq/normalization.html
        18 * 4
    }
}

fn chunk_boundary(text: &str, budget: usize) -> Result<usize, IndexError> {
    let mut left = budget;
    let mut end = 0;
    let mut last_line = None;
    let mut last_sentence = None;
    let mut last_word = None;
    let mut sentence_end = false;
    let mut has_content = false;
    for (offset, scalar) in text.char_indices() {
        let Some(remainder) = left.checked_sub(scalar_units(scalar)) else {
            break;
        };
        left = remainder;
        end = offset + scalar.len_utf8();
        has_content |= !scalar.is_whitespace();
        if has_content && scalar == '\n' {
            last_line = Some(end);
        }
        if has_content && scalar.is_whitespace() {
            last_word = Some(end);
            if sentence_end {
                last_sentence = Some(end);
            }
        }
        sentence_end = matches!(scalar, '.' | '?' | '!');
    }
    if end == 0 {
        return Err(context_limit_error());
    }
    if end == text.len() {
        return Ok(end);
    }
    Ok(last_line.or(last_sentence).or(last_word).unwrap_or(end))
}

/// Splits a chunk rejected by the provider into two nonempty UTF-8 slices.
pub fn bisect_document_chunk(content: &str) -> Result<(&str, &str), IndexError> {
    let midpoint = content.len() / 2;
    let boundary = content
        .char_indices()
        .skip(1)
        .map(|(offset, _)| offset)
        .min_by_key(|&offset| offset.abs_diff(midpoint))
        .ok_or_else(context_limit_error)?;
    Ok(content.split_at(boundary))
}

fn context_limit_error() -> IndexError {
    IndexError {
        code: IndexErrorCode::ContextLimitExceeded,
        message: "Embedding content cannot fit the model context window.".to_owned(),
    }
}

/// Normalizes and combines chunk vectors using their exact content-token counts.
pub fn encode_and_validate_vector(
    chunk_vectors: &[(usize, Vec<f32>)],
    expected_dimension: usize,
) -> Result<BinaryVector, IndexError> {
    if chunk_vectors.is_empty() || expected_dimension == 0 {
        return Err(invalid_vector());
    }

    let mut combined = vec![0.0_f64; expected_dimension];
    let mut total_weight = 0.0;
    for (token_count, vector) in chunk_vectors {
        if *token_count == 0 {
            return Err(invalid_vector());
        }
        let weight = *token_count as f64;
        let norm = valid_norm(vector, expected_dimension)?;
        for (sum, value) in combined.iter_mut().zip(vector) {
            *sum += f64::from(*value) / norm * weight;
        }
        total_weight += weight;
    }

    combined.iter_mut().for_each(|value| *value /= total_weight);
    let norm = combined
        .iter()
        .map(|value| value * value)
        .sum::<f64>()
        .sqrt();
    if !norm.is_finite() || norm <= 0.0 {
        return Err(invalid_vector());
    }
    let encoded: Vec<f32> = combined.iter().map(|value| (value / norm) as f32).collect();
    let norm_sq = encoded.iter().map(|value| value * value).sum::<f32>();
    if !norm_sq.is_finite() || norm_sq <= 0.0 {
        return Err(invalid_vector());
    }
    Ok(BinaryVector {
        dimension: expected_dimension,
        bytes_le: encoded.into_iter().flat_map(f32::to_le_bytes).collect(),
    })
}

fn invalid_vector() -> IndexError {
    IndexError {
        code: IndexErrorCode::InvalidVector,
        message: "The embedding provider returned an invalid vector.".to_owned(),
    }
}

fn valid_norm(vector: &[f32], expected_dimension: usize) -> Result<f64, IndexError> {
    if vector.len() != expected_dimension {
        return Err(invalid_vector());
    }
    let norm = vector_norm(vector.iter().copied());
    if !norm.is_finite() || norm <= 0.0 {
        return Err(invalid_vector());
    }
    Ok(norm)
}

fn vector_norm(values: impl Iterator<Item = f32>) -> f64 {
    values
        .map(|value| f64::from(value).powi(2))
        .sum::<f64>()
        .sqrt()
}

pub(super) fn is_valid_cached_vector(bytes: &[u8], dimension: usize) -> bool {
    let (values, remainder) = bytes.as_chunks::<{ size_of::<f32>() }>();
    if dimension == 0 || values.len() != dimension || !remainder.is_empty() {
        return false;
    }
    // The encoder rounds each component to f32 after unit normalization.
    let norm = vector_norm(values.iter().copied().map(f32::from_le_bytes));
    (norm - 1.0).abs() <= f64::from(f32::EPSILON)
}

pub(super) fn validate_embedding_batch(
    vectors: &[Vec<f32>],
    expected_count: usize,
    expected_dimension: Option<usize>,
) -> Result<usize, IndexError> {
    if vectors.len() != expected_count || expected_count == 0 {
        return Err(invalid_vector());
    }
    let dimension = expected_dimension.unwrap_or_else(|| vectors[0].len());
    for vector in vectors {
        valid_norm(vector, dimension)?;
    }
    Ok(dimension)
}

struct QueryCache<'a> {
    capacity: usize,
    order: VecDeque<&'a str>,
    entries: HashMap<&'a str, CachedQuery>,
}

enum CachedQuery {
    Pending(usize),
    Ready(Vec<f32>),
}

impl<'a> QueryCache<'a> {
    fn record_access(&mut self, query: &'a str, sequence: usize) -> bool {
        if self.capacity == 0 || !query.starts_with(QUERY_PREFIX) {
            return false;
        }
        let hit = match self.entries.get(query) {
            Some(CachedQuery::Pending(_)) => true,
            Some(CachedQuery::Ready(vector)) => !vector.is_empty(),
            None => false,
        };
        if hit {
            if let Some(position) = self.order.iter().position(|input| *input == query) {
                self.order.remove(position);
            }
        } else {
            if self.order.len() == self.capacity
                && let Some(evicted) = self.order.pop_front()
            {
                self.entries.remove(evicted);
            }
            self.entries.insert(query, CachedQuery::Pending(sequence));
        }
        self.order.push_back(query);
        hit
    }

    fn store(&mut self, query: &str, request: usize, vector: Vec<f32>) {
        if let Some(entry) = self.entries.get_mut(query)
            && matches!(&*entry, CachedQuery::Pending(sequence) if *sequence == request)
        {
            *entry = CachedQuery::Ready(vector);
        }
    }
}

/// Dispatches interactive batches before background batches for the supplied queue.
pub fn run_embedding_scheduler(
    jobs: &[ScheduledEmbeddingJob],
    query_cache_entries: usize,
    batch_max_inputs: usize,
    provider: &mut dyn EmbeddingProvider,
) -> Result<EmbeddingSchedulerReport, IndexError> {
    let mut report = EmbeddingSchedulerReport {
        batches_dispatched: 0,
        max_background_batch_size: 0,
        query_cache_hits: 0,
        keep_alive: EMBEDDING_KEEP_ALIVE.to_owned(),
        digest_checks_performed: 0,
    };
    if jobs.iter().all(|job| job.inputs.is_empty()) {
        return Ok(report);
    }
    if batch_max_inputs == 0 {
        return Err(IndexError {
            code: IndexErrorCode::EmbeddingsUnavailable,
            message: "The embedding batch limit must be positive.".to_owned(),
        });
    }

    verify_model_digest(&pinned_embedding_model(), &provider.check_model_digest()?)?;
    report.digest_checks_performed += 1;

    let mut cache = QueryCache {
        capacity: query_cache_entries,
        order: VecDeque::new(),
        entries: HashMap::new(),
    };
    let mut dimension = None;
    for lane in [
        EmbeddingQueueLane::Interactive,
        EmbeddingQueueLane::Background,
    ] {
        let mut requests = jobs
            .iter()
            .filter(|job| job.lane == lane)
            .flat_map(|job| job.inputs.iter().map(String::as_str))
            .enumerate();
        let limit = if lane == EmbeddingQueueLane::Background {
            batch_max_inputs.min(BACKGROUND_BATCH_LIMIT)
        } else {
            batch_max_inputs
        };

        loop {
            let batch: Vec<_> = requests
                .by_ref()
                .filter(|&(sequence, input)| {
                    if lane == EmbeddingQueueLane::Interactive
                        && cache.record_access(input, sequence)
                    {
                        report.query_cache_hits += 1;
                        false
                    } else {
                        true
                    }
                })
                .take(limit)
                .collect();
            if batch.is_empty() {
                break;
            }
            let inputs: Vec<_> = batch.iter().map(|&(_, input)| input.to_owned()).collect();
            let vectors = provider.embed_batch(&inputs, EMBEDDING_KEEP_ALIVE)?;
            dimension = Some(validate_embedding_batch(&vectors, inputs.len(), dimension)?);
            report.batches_dispatched += 1;
            if lane == EmbeddingQueueLane::Interactive {
                for ((sequence, query), vector) in batch.into_iter().zip(vectors) {
                    cache.store(query, sequence, vector);
                }
            } else {
                report.max_background_batch_size =
                    report.max_background_batch_size.max(inputs.len());
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
