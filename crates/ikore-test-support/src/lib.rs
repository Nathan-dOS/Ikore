#![allow(
    clippy::unwrap_used,
    reason = "Test-only harnesses fail immediately when fixture setup is invalid"
)]
pub mod approved_feature;
pub mod brownfield_benchmark;
pub mod brownfield_graph_benchmark;
pub mod composition_benchmark;
pub mod composition_replies;
#[cfg(test)]
mod contracts;
mod controlled_gateway;
mod core_harness;
mod doubles;
#[cfg(windows)]
pub mod f28_bench;
pub mod f28_visual_fixtures;
mod http_fixture;
pub mod notes_fixture;
mod parity;
pub mod prompt_inventory;
pub mod pulsation_benchmark;
mod pulsation_fixture;
pub mod sky_bench;
pub mod waiting_checkpoint;

pub use controlled_gateway::ControlledLlmGateway;
pub use core_harness::{
    CoreTestHarness, DatabaseVersion, IsolatedTestEnvironment, migrate_up_to, open_isolated_core,
    upgrade_backup_prefix,
};
pub use doubles::{
    FixedEmbeddingGateway, FixedJitter, ManualClock, MemoryClipboard, MemoryCredentialSetPause,
    MemoryCredentialStore, ScriptedPathPicker,
};
pub use http_fixture::{RecordedRequest, ScriptedHttpServer, ScriptedResponse};
/// Moved to `ikore-core` so the app's pulsation report shares it (ADR-027 M6).
pub use ikore_core::reports::analysis as pulsation_analysis;
pub use parity::{ParityArea, ParityCase, ParityLedger, ParityStatus};
pub use pulsation_fixture::{LegacyPulseLayout, PulsationFixture};
