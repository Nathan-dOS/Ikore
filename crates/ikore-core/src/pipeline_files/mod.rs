//! Repository pipeline definitions (`.ikore/pipelines/<id>.yaml`, `N49`) read strictly (`N98`).
//!
//! [`parse_pipeline_file`] is the only way a pipeline file becomes a [`PipelineFileV1`]: the raw
//! size is checked before parsing, the YAML is read into a positioned tree with every structural
//! limit applied as it arrives (duplicate keys at any depth, more than 100 alias expansions, texts
//! over 64 KiB, lists over 256 items), the contract is deserialized from that tree with the line
//! of each serde error, and [`PipelineFileV1::validate`] runs last with its violations placed on
//! the lines they name. Any problem refuses the whole file (`I20`).

pub mod access;
mod de;
pub mod digest;
pub mod execution;
pub mod graph;
pub mod sky_matrix;
/// Live edits, re-runs and generic agents live beside the engine in `persistence_service`.
pub use crate::persistence_service::{
    AddGenericOutcome, AddGenericRequest, GenericAgentSaved, GenericAgentView, GenericUse,
    LegacyExportOutcome, LegacyExportPreview, LoopActionOutcome, LoopStateView, ModelGate,
    NodeEditSaved, NodeEditStart,
};
mod libyaml;
pub mod registry;
mod tree;

use ikore_contracts::pipeline_file::{PipelineFileV1, check_raw_len};
use ikore_contracts::validation::ContractViolation;
use serde::{Deserialize, Serialize};

pub use tree::{
    MAX_ALIAS_EXPANSIONS, MAX_EXPANDED_NODES, MAX_EXPANDED_TEXT_BYTES, MAX_NESTING_DEPTH,
};

use crate::orchestration::ContentSha256;

/// Where repository pipeline definitions live on the active branch (`N49`, `F28-Q40`).
pub const PIPELINES_DIR: &str = ".ikore/pipelines";

/// True for a path inside [`PIPELINES_DIR`], compared without case as Windows does. Agents never
/// write there (`mediated_writes::read_for_write`): a definition is developer policy.
pub(crate) fn is_definition_path(relative: &str) -> bool {
    let normalized = relative.replace('\\', "/").to_lowercase();
    normalized == PIPELINES_DIR || normalized.starts_with(".ikore/pipelines/")
}

/// True when `relative` reaches [`PIPELINES_DIR`] on disk under `root`, whatever its spelling:
/// Windows resolves 8.3 short names (`IKORE~1/PIPELI~1`) and differing case to the same folder,
/// so the text alone is not enough. The existing part of the path is resolved by the file
/// system; the part still missing is compared as written.
pub(crate) fn resolves_to_definition(root: &std::path::Path, relative: &str) -> bool {
    is_definition_path(relative)
        || canonical_relative(root, relative).is_some_and(|resolved| is_definition_path(&resolved))
}

/// `relative` as the file system spells it under `root`, with `/` separators: the existing part
/// of the path is resolved (8.3 short names and case become the long names), the part still
/// missing is kept as written. `None` when the path leaves `root` or `root` is unreadable.
pub(crate) fn canonical_relative(root: &std::path::Path, relative: &str) -> Option<String> {
    let root = root.canonicalize().ok()?;
    let segments: Vec<&str> = relative
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    let mut existing = root.clone();
    let mut resolved = 0;
    for segment in &segments {
        let next = existing.join(segment);
        if std::fs::symlink_metadata(&next).is_err() {
            break;
        }
        existing = next;
        resolved += 1;
    }
    let mut full = existing.canonicalize().unwrap_or(existing);
    for segment in &segments[resolved..] {
        full.push(segment);
    }
    full.strip_prefix(&root)
        .ok()
        .map(|rest| rest.to_string_lossy().replace('\\', "/"))
}

/// One reason a pipeline file was refused, with the line the editor shows (`N98`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineFileProblem {
    /// Stable code, `pipeline_file.*`.
    pub code: String,
    /// Contract path (`agents[0].permissions`); empty for the whole file.
    pub path: String,
    /// 1-based line, absent only when the file was refused before it was read.
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub message: String,
}

impl PipelineFileProblem {
    /// How the canvas and the error list show the problem: `Line 42: ...`.
    pub fn display(&self) -> String {
        match self.line {
            Some(line) => format!("Line {line}: {}", self.message),
            None => self.message.clone(),
        }
    }

    fn placed(
        code: impl Into<String>,
        path: impl Into<String>,
        mark: libyaml::Mark,
        message: impl Into<String>,
    ) -> Self {
        let to_u32 = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        Self {
            code: code.into(),
            path: path.into(),
            line: Some(to_u32(mark.line)),
            column: Some(to_u32(mark.column)),
            message: message.into(),
        }
    }
}

/// A pipeline file that passed every check, with what is needed to place later findings.
#[derive(Debug, Clone)]
pub struct ParsedPipelineFile {
    pub file: PipelineFileV1,
    /// SHA-256 of the exact bytes read: the revision the registry and executions pin.
    pub content_sha256: String,
    root: tree::Node,
}

impl ParsedPipelineFile {
    /// Places a violation found after parsing (graph, scopes, policy) on the line it names.
    pub fn place(&self, violation: &ContractViolation) -> PipelineFileProblem {
        let node = self.root.locate(&violation.path);
        PipelineFileProblem::placed(
            violation.code.clone(),
            violation.path.clone(),
            node.mark,
            violation.message.clone(),
        )
    }
}

fn serde_code(message: &str) -> &'static str {
    if message.starts_with("unknown field") {
        "pipeline_file.unknown_field"
    } else if message.starts_with("missing field") {
        "pipeline_file.missing_field"
    } else if message.starts_with("invalid type") {
        "pipeline_file.invalid_type"
    } else if message.starts_with("invalid value") {
        "pipeline_file.invalid_value"
    } else if message.starts_with("unknown variant") {
        "pipeline_file.unknown_variant"
    } else if message.starts_with("invalid length") {
        "pipeline_file.invalid_length"
    } else if message.starts_with("duplicate field") {
        "pipeline_file.duplicate_key"
    } else {
        "pipeline_file.invalid_field"
    }
}

fn sentence(message: &str) -> String {
    let message = message.replace("unit value", "null");
    if message.ends_with('.') {
        message
    } else {
        format!("{message}.")
    }
}

/// Canonical YAML serialization of a [`PipelineFileV1`] for UI size validation and saves (`4B`).
pub fn serialize_pipeline_yaml(file: &PipelineFileV1) -> Result<String, String> {
    serde_yaml::to_string(file).map_err(|e| format!("Failed to serialize pipeline YAML: {e}"))
}

/// Reads one pipeline file strictly. Any problem refuses the whole file and lists every
/// semantic and graph violation, each with its line (`N98`, `I20`, `N51` rule 1).
pub fn parse_pipeline_file(bytes: &[u8]) -> Result<ParsedPipelineFile, Vec<PipelineFileProblem>> {
    let parsed = read_contract(bytes)?;
    let violations = graph::validate_graph(&parsed.file);
    if violations.is_empty() {
        Ok(parsed)
    } else {
        Err(violations
            .iter()
            .map(|violation| parsed.place(violation))
            .collect())
    }
}

/// The contract checks without the graph checks (they assume valid references).
pub(crate) fn read_contract(bytes: &[u8]) -> Result<ParsedPipelineFile, Vec<PipelineFileProblem>> {
    if let Some(violation) = check_raw_len(bytes.len()) {
        return Err(vec![PipelineFileProblem {
            code: violation.code,
            path: violation.path,
            line: None,
            column: None,
            message: violation.message,
        }]);
    }
    let root = tree::build(bytes).map_err(|problem| {
        vec![PipelineFileProblem::placed(
            problem.code,
            problem.path,
            problem.mark,
            problem.message,
        )]
    })?;
    let file = PipelineFileV1::deserialize(de::NodeDe::root(&root)).map_err(|error| {
        let mark = error.mark.unwrap_or(root.mark);
        vec![PipelineFileProblem::placed(
            serde_code(&error.message),
            error.path.clone().unwrap_or_default(),
            mark,
            sentence(&error.message),
        )]
    })?;
    let parsed = ParsedPipelineFile {
        file,
        content_sha256: ContentSha256::of(bytes).as_str().to_owned(),
        root,
    };
    let violations = parsed.file.validate();
    if violations.is_empty() {
        Ok(parsed)
    } else {
        Err(violations
            .iter()
            .map(|violation| parsed.place(violation))
            .collect())
    }
}

#[cfg(test)]
mod tests;
