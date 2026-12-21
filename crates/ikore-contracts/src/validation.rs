//! Unified validation errors and size limits shared by Feature 28 contracts.
//!
//! Implements the strict validation error model and structural size ceilings
//! required by `N98`:
//! - Structural errors (unknown fields, wrong types, invalid enum variants) are
//!   rejected directly by `serde` during deserialization.
//! - Semantic errors are collected exhaustively by `validate()` methods into
//!   `Vec<ContractViolation>`, each carrying a stable `snake_case` code, a
//!   readable field path (such as `agents[2].permissions`), and an English
//!   message.

use std::error::Error;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Maximum raw size of a repository pipeline file in bytes (`N98`: 256 KiB).
pub const MAX_PIPELINE_FILE_BYTES: usize = 256 * 1024;

/// Maximum UTF-8 byte length of any single text field in strict contracts (`N98`: 64 KiB).
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

/// Maximum number of items allowed in any bounded list or node collection (`N98`: 256).
pub const MAX_LIST_ITEMS: usize = 256;

/// A semantic contract validation error with a stable code, readable path, and message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContractViolation {
    /// Stable `snake_case` identifier prefixed by module area (e.g. `pipeline_file.output_exporter_missing`).
    pub code: String,
    /// Readable dot/index path locating the violation (e.g. `agents[2].permissions`), or empty for root-level errors.
    pub path: String,
    /// Human-readable diagnostic message in English.
    pub message: String,
}

impl ContractViolation {
    /// Creates a new `ContractViolation`.
    pub fn new(
        code: impl Into<String>,
        path: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ContractViolation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            write!(formatter, "{}: {}", self.code, self.message)
        } else {
            write!(formatter, "{} ({}): {}", self.code, self.path, self.message)
        }
    }
}

impl Error for ContractViolation {}

/// Joins a parent path prefix with a child field or index segment.
pub(crate) fn join_path(prefix: &str, segment: &str) -> String {
    if prefix.is_empty() {
        segment.to_owned()
    } else if segment.is_empty() {
        prefix.to_owned()
    } else if segment.starts_with('[') {
        format!("{prefix}{segment}")
    } else {
        format!("{prefix}.{segment}")
    }
}

/// Syntax problems detected in a repository-relative path or pattern without touching disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RelativePathProblem {
    Empty,
    Whitespace,
    ControlChar,
    Traversal,
    Absolute,
}

/// Checks a repository-relative path or pattern for emptiness, leading/trailing whitespace,
/// control characters, `..` traversal segments, and absolute/drive-qualified prefixes.
pub(crate) fn relative_path_problems(entry: &str) -> Vec<RelativePathProblem> {
    if entry.is_empty()
        || entry
            .chars()
            .all(|ch| ch.is_whitespace() && !ch.is_control())
    {
        return vec![RelativePathProblem::Empty];
    }

    let mut problems = Vec::new();
    let trimmed_non_control_ws =
        entry.trim_matches(|ch: char| ch.is_whitespace() && !ch.is_control());
    if trimmed_non_control_ws != entry {
        problems.push(RelativePathProblem::Whitespace);
    }
    if entry.chars().any(char::is_control) {
        problems.push(RelativePathProblem::ControlChar);
    }

    let candidate = entry.trim();
    if candidate.split(['/', '\\']).any(|segment| segment == "..") {
        problems.push(RelativePathProblem::Traversal);
    }
    let bytes = candidate.as_bytes();
    let has_drive_letter = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if candidate.starts_with('/') || candidate.starts_with('\\') || has_drive_letter {
        problems.push(RelativePathProblem::Absolute);
    }

    problems
}

/// Count compact JSON, including escaping and envelope fields, without allocating a
/// second copy of the payload. Stop as soon as the caller's budget is exhausted.
pub(crate) fn fits_json_budget(value: &impl serde::Serialize, limit: usize) -> bool {
    struct Budget(usize);
    impl std::io::Write for Budget {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(buf.len())
                .ok_or_else(|| std::io::Error::other("JSON budget exceeded"))?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Budget(limit), value).is_ok()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Contract unit tests assert exact serialization and error formatting."
)]
mod tests {
    use serde_json::json;

    use super::{
        ContractViolation, MAX_LIST_ITEMS, MAX_PIPELINE_FILE_BYTES, MAX_TEXT_BYTES,
        RelativePathProblem, relative_path_problems,
    };

    #[test]
    fn constants_match_n98_ceilings() {
        assert_eq!(MAX_PIPELINE_FILE_BYTES, 262_144);
        assert_eq!(MAX_TEXT_BYTES, 65_536);
        assert_eq!(MAX_LIST_ITEMS, 256);
    }

    #[test]
    fn violation_display_includes_path_only_when_present() {
        let with_path = ContractViolation::new(
            "pipeline_file.output_exporter_missing",
            "output.exporters",
            "An output port must name exactly one exporter agent.",
        );
        assert_eq!(
            with_path.to_string(),
            "pipeline_file.output_exporter_missing (output.exporters): An output port must name exactly one exporter agent."
        );

        let root_level =
            ContractViolation::new("pipeline_file.raw_too_large", "", "File exceeds 256 KiB.");
        assert_eq!(
            root_level.to_string(),
            "pipeline_file.raw_too_large: File exceeds 256 KiB."
        );
    }

    #[test]
    fn violation_round_trips_and_rejects_unknown_fields() {
        let violation = ContractViolation::new(
            "identity.id_invalid",
            "agents[2].permissions",
            "Identifier contains invalid characters.",
        );
        let value = serde_json::to_value(&violation).unwrap();
        assert_eq!(
            value,
            json!({
                "code": "identity.id_invalid",
                "path": "agents[2].permissions",
                "message": "Identifier contains invalid characters."
            })
        );
        assert_eq!(
            serde_json::from_value::<ContractViolation>(value).unwrap(),
            violation
        );

        let extra = json!({
            "code": "identity.id_invalid",
            "path": "agents[2].permissions",
            "message": "Invalid",
            "extra": true
        });
        assert!(serde_json::from_value::<ContractViolation>(extra).is_err());
    }

    #[test]
    fn relative_path_problems_allows_valid_names_and_flags_each_problem() {
        assert!(relative_path_problems("a..b").is_empty());
        assert!(relative_path_problems("crates/ikore-contracts/src").is_empty());
        assert!(relative_path_problems("tests/**/*.rs").is_empty());

        assert_eq!(relative_path_problems(""), vec![RelativePathProblem::Empty]);
        assert_eq!(
            relative_path_problems("   "),
            vec![RelativePathProblem::Empty]
        );
        assert_eq!(
            relative_path_problems(".."),
            vec![RelativePathProblem::Traversal]
        );
        assert_eq!(
            relative_path_problems("a/../b"),
            vec![RelativePathProblem::Traversal]
        );
        assert_eq!(
            relative_path_problems(r"a\..\b"),
            vec![RelativePathProblem::Traversal]
        );
        assert_eq!(
            relative_path_problems("/x"),
            vec![RelativePathProblem::Absolute]
        );
        assert_eq!(
            relative_path_problems(r"\\srv\x"),
            vec![RelativePathProblem::Absolute]
        );
        assert_eq!(
            relative_path_problems(r"C:\x"),
            vec![RelativePathProblem::Absolute]
        );
        assert_eq!(
            relative_path_problems("c:x"),
            vec![RelativePathProblem::Absolute]
        );
        assert_eq!(
            relative_path_problems(" src"),
            vec![RelativePathProblem::Whitespace]
        );
        assert_eq!(
            relative_path_problems("src\n"),
            vec![RelativePathProblem::ControlChar]
        );
        assert_eq!(
            relative_path_problems("src\0a"),
            vec![RelativePathProblem::ControlChar]
        );
    }
}
