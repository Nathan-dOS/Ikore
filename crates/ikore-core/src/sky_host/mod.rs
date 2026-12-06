//! The Sky host inside `ikore-core` (`3-Q1` decision, slice `4e`).
//!
//! Everything of the Sky that touches `ikore.db`, `AppCore`, processes, or the network lives
//! here: execution tokens and step states (`runtime`, `step_state`), the MCP listener and the
//! `ikore-mcp` launcher (`listener`, `mcp_bridge`), the batched `E8` writer (`audit`, `writer`),
//! `sky_events` (`events`), the Ollama provider (`ollama`), and the runtime of one database
//! with the Companion's reading of the Sky (`app`). The domain itself is `ikore-sky`.

pub mod agent_policy;
pub(crate) mod agent_session;
pub mod app;
pub mod audit;
pub mod branch;
pub mod conflicts;
pub mod events;
pub mod git_runner;
pub mod git_state;
pub mod head_watcher;
pub mod human_edit_watcher;
pub mod listener;
#[cfg(test)]
mod listener_tests;
pub mod mcp_bridge;
pub mod ollama;
pub mod runtime;
#[cfg(test)]
mod runtime_tests;
pub mod step_state;
pub mod writer;

/// Returns the fixed Ollama model tag pinned by Sky's embedding index (4-Q121 R8).
pub fn pinned_embedding_model_tag() -> String {
    ikore_sky::index::pinned_embedding_model().tag
}
