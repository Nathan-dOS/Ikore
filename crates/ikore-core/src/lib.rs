// Os DTOs de erro Serde permanecem por valor porque também são persistidos e
// exercitados nos contratos tipados do core.
#![allow(clippy::result_large_err)]
#![allow(clippy::too_many_arguments)]

pub use ikore_terminal::http_client;
pub use ikore_text_policy::agent_output_language;
pub mod agent_runtime;
pub use ikore_terminal::agent_timeout;
pub mod app_core;
pub mod app_names;
pub mod app_sounds;
pub mod attestation;
pub mod chat_service;
pub mod companion_dock;
pub mod companion_drawings;
pub mod companion_notes;
pub mod companion_reach;
pub mod custom_pipelines;
pub mod document_cache;
pub mod embedding_service;
pub mod events;
pub mod exchange;
pub mod feature_forge;
pub mod git_tool;
pub mod history;
pub mod host;
pub mod llm;
pub mod mcp;
pub mod mediated_writes;
pub mod orchestration;
pub mod persistence_service;
pub mod pipeline_files;
pub mod project_deletion;
pub use ikore_terminal::quota;
pub mod reports;
pub mod repository_context;
pub mod sanitization;
#[path = "host_redaction.rs"]
pub mod secret_redactor;
pub mod sky_host;
#[cfg(test)]
mod sky_red_tests;
pub mod sky_survey;
pub mod sky_ui;
pub mod stage_briefs;
pub mod stage_verifiers;
pub mod terminals;
mod terminals_host;
pub mod toolbox;
pub mod usage;
pub mod voice;
pub mod workspace_reading;
pub mod workspace_service;

pub use agent_timeout::{AgentTimeoutPolicy, ProgressWatchdog, TimeoutReason};
pub use app_core::{AppCore, AppCoreDependencies, AppPaths, DataDirectoryLock};
pub use events::{AppEvent, AppEventBus};

pub(crate) use ikore_text_policy::lower_hex;

/// Stream large snapshots and managed cache files without buffering them in memory.
fn file_digest(path: &std::path::Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut hash = Sha256::new();
    let mut file = std::fs::File::open(path)?;
    let mut buffer = [0u8; 16384];
    loop {
        let size = file.read(&mut buffer)?;
        if size == 0 {
            break;
        }
        hash.update(&buffer[..size]);
    }
    Ok(lower_hex(&hash.finalize()))
}
