//! Query embeddings, computed before and outside the search itself (`E5`, `E7`, `L7`, `4-Q46`).
//!
//! The search receives ready vectors, or the absence of them, which degrades the query. This
//! keeps the HTTP call to the embedding provider out of the bounded search pool: a caller embeds
//! first, then takes a pool slot, then searches.

use std::collections::HashMap;

use crate::index::{
    EmbeddingProvider, EmbeddingQueueLane, IndexError, ScheduledEmbeddingJob,
    build_query_embedding_input, encode_and_validate_vector, pinned_embedding_model,
    run_embedding_scheduler, split_document_chunks,
};
use crate::tools::ToolErrorCode;

use super::source::tool_error;
use super::{SearchQuery, SearchRequest};

/// Entries of the query cache (`sky.embed.query_cache_entries`).
const QUERY_CACHE_ENTRIES: usize = 1_024;
/// Inputs per embedding request (`sky.embed.batch_max_inputs`).
const BATCH_MAX_INPUTS: usize = 32;

/// The embedding state of one query of a batch.
#[derive(Debug, Clone, PartialEq)]
pub enum QueryVector {
    /// An exact selector (`symbol`, `path`) needs no embedding.
    NotNeeded,
    /// A unit vector ready for the cosine computations.
    Ready(Vec<f32>),
    /// The provider was absent, rejected, or returned an invalid vector. The query degrades.
    Unavailable,
}

/// One entry per query of the request, in request order.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryEmbeddings {
    vectors: Vec<QueryVector>,
}

impl QueryEmbeddings {
    pub fn new(vectors: Vec<QueryVector>) -> Self {
        Self { vectors }
    }

    /// Every semantic query unavailable and every exact selector not needing a vector.
    pub fn unavailable(request: &SearchRequest) -> Self {
        Self::new(
            request
                .queries
                .iter()
                .map(|query| match query.text() {
                    Some(_) => QueryVector::Unavailable,
                    None => QueryVector::NotNeeded,
                })
                .collect(),
        )
    }

    pub fn vectors(&self) -> &[QueryVector] {
        &self.vectors
    }
}

impl SearchQuery {
    /// The free-text part of a semantic query, or `None` for an exact selector.
    pub(super) fn text(&self) -> Option<&str> {
        match self {
            Self::Project { query }
            | Self::Feature { query }
            | Self::Stage { query }
            | Self::Kind { query, .. }
            | Self::Language { query, .. }
            | Self::Docs { query }
            | Self::Recent { query, .. } => Some(query),
            Self::Symbol { .. } | Self::Path { .. } => None,
        }
    }
}

/// Records every vector the provider returns, so the scheduler's result can be read back.
struct RecordingProvider<'a> {
    inner: &'a mut dyn EmbeddingProvider,
    seen: HashMap<String, Vec<f32>>,
}

impl EmbeddingProvider for RecordingProvider<'_> {
    fn embed_batch(
        &mut self,
        inputs: &[String],
        keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError> {
        let vectors = self.inner.embed_batch(inputs, keep_alive)?;
        for (input, vector) in inputs.iter().zip(&vectors) {
            self.seen.insert(input.clone(), vector.clone());
        }
        Ok(vectors)
    }

    fn check_model_digest(&mut self) -> Result<String, IndexError> {
        self.inner.check_model_digest()
    }
}

/// Embeds the semantic queries of a batch on the interactive lane (`E7`).
///
/// A query longer than the model window is refused with `invalid_query` instead of being
/// truncated. With no provider, a digest that differs from the pinned manifest, a provider
/// failure, or an invalid vector, the affected queries come back [`QueryVector::Unavailable`]
/// and the search degrades them to lexical results (`SS-R13`).
pub fn embed_search_queries(
    request: &SearchRequest,
    provider: Option<&mut dyn EmbeddingProvider>,
) -> Result<QueryEmbeddings, crate::tools::ToolErrorEnvelope> {
    let pin = pinned_embedding_model();
    let invalid = || tool_error(ToolErrorCode::InvalidQuery, "Invalid search query.");
    let mut inputs: Vec<String> = Vec::new();
    for query in &request.queries {
        if let Some(text) = query.text() {
            let fits = !text.trim().is_empty()
                && split_document_chunks(text, &pin).is_ok_and(|chunks| chunks.len() == 1);
            if !fits {
                return Err(invalid());
            }
            let input = build_query_embedding_input(text);
            if !inputs.contains(&input) {
                inputs.push(input);
            }
        }
    }
    if inputs.is_empty() {
        return Ok(QueryEmbeddings::unavailable(request));
    }
    let Some(provider) = provider else {
        return Ok(QueryEmbeddings::unavailable(request));
    };
    let mut recorder = RecordingProvider {
        inner: provider,
        seen: HashMap::new(),
    };
    let job = ScheduledEmbeddingJob {
        lane: EmbeddingQueueLane::Interactive,
        inputs: inputs.clone(),
    };
    if run_embedding_scheduler(&[job], QUERY_CACHE_ENTRIES, BATCH_MAX_INPUTS, &mut recorder)
        .is_err()
    {
        return Ok(QueryEmbeddings::unavailable(request));
    }
    let vectors = request
        .queries
        .iter()
        .map(|query| {
            let Some(text) = query.text() else {
                return QueryVector::NotNeeded;
            };
            recorder
                .seen
                .get(&build_query_embedding_input(text))
                .and_then(|raw| encode_and_validate_vector(&[(1, raw.clone())], pin.dimension).ok())
                .map_or(QueryVector::Unavailable, |encoded| {
                    QueryVector::Ready(
                        encoded
                            .bytes_le
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|chunk| f32::from_le_bytes(*chunk))
                            .collect(),
                    )
                })
        })
        .collect();
    Ok(QueryEmbeddings::new(vectors))
}
