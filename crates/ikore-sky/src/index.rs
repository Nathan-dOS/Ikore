//! Reconstructible Sky index, embeddings, FTS5, generations, and scale metrics (`SS-R01`–`SS-R04`, `SS-R11`, `2-Q2`, `2-Q5`, `E7`, `E8`, `E9`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::coordinates::LanguageProfile;
use crate::observatory::StarId;

mod database;
mod embeddings;
mod events;
pub use events::{GenerationEvents, active_branch_generations, derive_generation_events};
mod generations;
pub use generations::{
    ConstellationDelta, prune_retired_generations, publish_generation_delta,
    publish_generation_delta_from_root, publish_generation_delta_with_paths,
    publish_generation_delta_with_paths_and_cause, relabel_generation_same_tree,
};
mod git_state;
pub use git_state::{
    GitArrivalAction, IsolatedRebuildOutcome, PersistedGitImportReport,
    active_generation_for_branch, affected_stars_in_generation, anchored_code_paths_in_generation,
    clone_generation_to_branch_same_tree, contains_git_conflict_markers, insert_git_import_report,
    list_git_import_reports, live_constellation_paths, oldest_retained_generation_created_at,
    read_star_state_in_branch, rebuild_index_isolating_invalid_stars,
};
mod lexical;
mod metrics;
mod projection;
mod rebuild;
mod reconcile;
mod snapshot;
mod wordpiece;

pub use database::{open_sky_index, sky_index_artifact_paths};
pub use lexical::fts5_search_stars;
pub(crate) use metrics::symbol_region;
pub use metrics::{
    PublicSymbolRow, PublicSymbolTable, compute_scale_parameters, compute_sky_metrics,
};
pub use rebuild::{rebuild_index, rebuild_index_with_cause};
pub use reconcile::{DocumentTokenCounter, reconcile_pending_embeddings};
pub use snapshot::{
    DecisionStarRecord, GenerationRows, QuarantinedStarRow, SkyDecisionUnit, SnapshotConstellation,
    SnapshotCoordinate, SnapshotLine, SnapshotStar, feature_star_ids_in_document_order,
    read_generation_rows, read_host_internal_decisions, read_quarantined_stars,
};
pub use wordpiece::{VOCABULARY_SHA256, WordPieceTokenCounter, wordpiece_tokens};

#[cfg(test)]
mod tests;

pub use embeddings::{
    bisect_document_chunk, build_constellation_embedding_input,
    build_constellation_embedding_input_from_markdown, build_document_embedding_input,
    build_query_embedding_input, build_star_embedding_input, encode_and_validate_vector,
    pinned_embedding_model, ratified_embedding_prefixes, run_embedding_scheduler,
    split_document_chunks, verify_model_digest,
};

/// Journal mode of `sky/<project_id>.sqlite` (`2-Q5`, `2-Q3`, `E8`).
///
/// By decision `2-Q5`, the Sky index opens exclusively in `WAL` mode; no configurable
/// `DELETE` rollback journal path exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IndexJournalMode {
    Wal,
}

/// Pinned local embedding model identity (`SS` embedding table, `D11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingModelPin {
    pub tag: String,
    pub manifest_sha256: String,
    pub dimension: usize,
    pub max_context_tokens: usize,
}

/// Ratified Nomic embedding prefixes (`2-Q2`, `SS-R03`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingPrefixes {
    pub query: String,
    pub document: String,
}

/// Generation identity in `sky/<project_id>.sqlite` (`SS-R01`, `E9`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GenerationIdentity {
    pub project_id: String,
    pub branch_ref: String,
    pub head_oid: String,
    pub format_version: u32,
    pub seq: u64,
}

/// Prepared embedding projection and cache identity (`SS-R02`, `SS-R03`, `CO-R11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingProjection {
    pub normalized_text: String,
    pub prefixed_text: String,
    pub cache_key_sha256: String,
}

/// Encoded binary `f32` little-endian unit vector (`SS-R03`, `D9`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryVector {
    pub dimension: usize,
    pub bytes_le: Vec<u8>,
}

/// FTS5 BM25 hit candidate (`SS-R04`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LexicalHit {
    pub star_id: StarId,
    pub bm25_score: f64,
}

/// Measured repository and graph metrics persisted in `sky_metrics` (`SS-R11`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkyMetrics {
    pub constellations: usize,
    pub searchable_stars: usize,
    pub unique_lines: usize,
    pub files_by_language: BTreeMap<LanguageProfile, usize>,
    pub lines_by_language: BTreeMap<LanguageProfile, usize>,
    pub public_symbols: usize,
    pub mean_degree: f64,
    pub median_degree: usize,
    pub p95_degree: usize,
    pub max_degree: usize,
}

/// Derived scale parameters computed from `SkyMetrics` (`SS-R11`, `C12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScaleParameters {
    pub cluster_degree_threshold: usize,
    pub constellation_cap: usize,
    pub expansion_depth: usize,
    pub ordinary_seeds: usize,
    pub use_hnsw: bool,
}

/// Priority lane for the asynchronous Ollama embedding batch scheduler (`E7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddingQueueLane {
    Interactive,
    Background,
}

/// Scheduled embedding batch request (`E7`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledEmbeddingJob {
    pub lane: EmbeddingQueueLane,
    pub inputs: Vec<String>,
}

/// Collaborator trait abstracting the local embedding provider (`POST /api/embed`, `E7`, `HE-R09`).
pub trait EmbeddingProvider {
    fn embed_batch(
        &mut self,
        inputs: &[String],
        keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError>;
    fn check_model_digest(&mut self) -> Result<String, IndexError>;

    /// Declares the provider's Ollama `keep_alive` residency policy for document updates (`E7`, `4-Q24`).
    ///
    /// Returning `None` (the default) signals that no residency policy is declared; unless
    /// [`Self::embed_document_updates`] is overridden, the default update path returns
    /// [`IndexErrorCode::EmbeddingsUnavailable`] without invoking `embed_batch`.
    fn document_update_keep_alive(&self) -> Option<&str> {
        None
    }

    /// Embeds document updates using the provider's declared residency policy (`E7`, `4-Q21`, `4-Q24`).
    ///
    /// When not overridden, delegates to [`Self::embed_batch`] only if
    /// [`Self::document_update_keep_alive`] returns `Some(keep_alive)` with a non-empty policy;
    /// otherwise returns [`IndexErrorCode::EmbeddingsUnavailable`] without calling `embed_batch`.
    fn embed_document_updates(&mut self, inputs: &[String]) -> Result<Vec<Vec<f32>>, IndexError> {
        let Some(keep_alive) = self
            .document_update_keep_alive()
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
        else {
            return Err(IndexError {
                code: IndexErrorCode::EmbeddingsUnavailable,
                message: "Local embedding residency policy is unavailable.".to_owned(),
            });
        };
        self.embed_batch(inputs, &keep_alive)
    }
}

/// Observable summary of the asynchronous embedding batch scheduler (`E7`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingSchedulerReport {
    pub batches_dispatched: usize,
    pub max_background_batch_size: usize,
    pub query_cache_hits: usize,
    pub keep_alive: String,
    pub digest_checks_performed: usize,
}

/// Observable handle metadata for an opened `sky/<project_id>.sqlite` index (`E8`, `2-Q5`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyIndexHandle {
    pub sqlite_path: PathBuf,
    pub journal_mode: IndexJournalMode,
    pub active_generation: Option<GenerationIdentity>,
}

/// Error codes for index lifecycle and vector checks (`SS-R01`, `SS-R03`, `SS-R13`, `BS-R12`, `BS-R13`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexErrorCode {
    UnsupportedObservatoryFormat,
    IndexUnavailable,
    InvalidVector,
    ModelDigestMismatch,
    EmbeddingsUnavailable,
    ContextLimitExceeded,
    StarSecret,
    SanitizationFailed,
}

/// Structured index error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexError {
    pub code: IndexErrorCode,
    pub message: String,
}
