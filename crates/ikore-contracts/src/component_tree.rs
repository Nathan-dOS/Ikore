//! Closed JSON UI-as-data tree (`ComponentTreeV1`) for checkpoints and prompts.
//!
//! Implements the pure presentation tree contract for `N228` (and `N114`):
//! - Closed catalog of exactly eight native components (`checkpoint_card`,
//!   `criterion_table`, `diff_note`, `metric`, `timeline`, `callout`,
//!   `file_list`, `question_card`) with `deny_unknown_fields`.
//! - Explicit `TreeProvenance` (`host` vs `agent_written`) so agent-authored
//!   trees remain restricted to the active `TreeProfile` subset while host trees
//!   may use any of the eight components.
//! - Structural safety bound [`MAX_COMPONENT_TREE_DEPTH`] (`8`, non-product
//!   recursion guard, subject to confirmation in `3C`) and `N98` list/text
//!   ceilings.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::validation::{
    ContractViolation, MAX_LIST_ITEMS, MAX_TEXT_BYTES, RelativePathProblem, relative_path_problems,
};

/// Current schema version of [`ComponentTreeV1`].
pub const COMPONENT_TREE_SCHEMA_VERSION: u32 = 1;

/// Structural recursion depth limit for nested `checkpoint_card` nodes.
///
/// This is a safety bound rather than a product tuning parameter (recorded for
/// confirmation in Sublayer `3C`).
pub const MAX_COMPONENT_TREE_DEPTH: usize = 8;
/// Total compact JSON of all cards, including labels and nested components (F28-Q49).
pub const MAX_COMPONENT_TREE_BYTES: usize = 256 * 1024;

/// Origin of a [`ComponentTreeV1`] (`N228`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeProvenance {
    Host,
    AgentWritten,
}

/// Semantic emphasis tone shared across tree components (`N228`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Info,
    Ok,
    Warning,
    Danger,
}

/// Evaluation state of one criterion row (`N228`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CriterionStatus {
    Pass,
    Fail,
    Unknown,
    NotApplicable,
}

/// File change kind displayed inside a `file_list` component (`N228`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChange {
    Added,
    Modified,
    Deleted,
    Renamed,
}

/// One row in a `criterion_table` component (`N228`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CriterionRow {
    pub criterion: String,
    pub status: CriterionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One entry in a `timeline` component (`N228`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TimelineEntry {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_unix_ms: Option<i64>,
    pub state: Tone,
}

/// One file item in a `file_list` component (`N228`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileEntry {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<FileChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One selectable option in a `question_card` component (`N228`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
}

/// Closed eight-component union for [`ComponentTreeV1`] (`N228`).
///
/// Only `CheckpointCard` accepts nested `children`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ComponentV1 {
    CheckpointCard {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        tone: Tone,
        #[serde(default)]
        children: Vec<ComponentV1>,
    },
    CriterionTable {
        rows: Vec<CriterionRow>,
    },
    DiffNote {
        file: String,
        line_start: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_end: Option<u32>,
        note: String,
        severity: Tone,
    },
    Metric {
        label: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    Timeline {
        entries: Vec<TimelineEntry>,
    },
    Callout {
        tone: Tone,
        text: String,
    },
    FileList {
        files: Vec<FileEntry>,
    },
    QuestionCard {
        question_id: String,
        prompt: String,
        options: Vec<QuestionOption>,
        #[serde(default)]
        allow_free_text: bool,
    },
}

impl ComponentV1 {
    /// Returns the wire `kind` tag of this component.
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::CheckpointCard { .. } => "checkpoint_card",
            Self::CriterionTable { .. } => "criterion_table",
            Self::DiffNote { .. } => "diff_note",
            Self::Metric { .. } => "metric",
            Self::Timeline { .. } => "timeline",
            Self::Callout { .. } => "callout",
            Self::FileList { .. } => "file_list",
            Self::QuestionCard { .. } => "question_card",
        }
    }
}

/// Allowed component subset profile for `AgentWritten` trees (`N228`, `N114`).
///
/// Proposed initial subsets for Sublayer `0A`; may be refined in Sublayer `3C`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeProfile {
    CheckpointReview,
    QuestionPrompt,
    OneLineSummary,
}

impl TreeProfile {
    /// Returns the component `kind` names permitted for `AgentWritten` trees under this profile.
    pub const fn allowed_kinds(self) -> &'static [&'static str] {
        match self {
            Self::CheckpointReview => &[
                "checkpoint_card",
                "criterion_table",
                "diff_note",
                "metric",
                "timeline",
                "callout",
                "file_list",
            ],
            Self::QuestionPrompt => &["question_card", "callout"],
            Self::OneLineSummary => &["metric"],
        }
    }
}

/// Versioned root container of a native component tree (`N228`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComponentTreeV1 {
    pub schema_version: u32,
    pub provenance: TreeProvenance,
    #[serde(default)]
    pub root: Vec<ComponentV1>,
}

impl ComponentTreeV1 {
    /// Whether this complete host or agent projection fits the checkpoint wire budget.
    pub fn within_byte_budget(&self) -> bool {
        crate::validation::fits_json_budget(self, MAX_COMPONENT_TREE_BYTES)
    }

    /// Validates schema version, depth ceiling, total node and list ceilings,
    /// required text, relative paths, `AgentWritten` profile restrictions, and
    /// component invariants (`N228`, `N98`).
    pub fn validate(&self, profile: TreeProfile) -> Vec<ContractViolation> {
        let mut violations = Vec::new();
        if self.schema_version != COMPONENT_TREE_SCHEMA_VERSION {
            violations.push(ContractViolation::new(
                "component_tree.schema_version_unsupported",
                "schemaVersion",
                format!(
                    "Only component tree schema version {COMPONENT_TREE_SCHEMA_VERSION} is supported."
                ),
            ));
        }

        if self.root.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "component_tree.list_too_large",
                "root",
                format!("Root component list cannot exceed {MAX_LIST_ITEMS} items."),
            ));
        }

        let mut total_nodes = 0usize;
        let mut seen_question_ids: HashSet<&str> = HashSet::new();
        let allowed = profile.allowed_kinds();
        for (index, node) in self.root.iter().enumerate() {
            validate_node(
                node,
                self.provenance,
                allowed,
                1,
                &format!("root[{index}]"),
                &mut total_nodes,
                &mut seen_question_ids,
                &mut violations,
            );
        }

        if violations.is_empty() && !self.within_byte_budget() {
            violations.push(ContractViolation::new(
                "component_tree.too_large",
                "root",
                format!(
                    "Checkpoint cards together cannot exceed {MAX_COMPONENT_TREE_BYTES} JSON bytes."
                ),
            ));
        }
        if total_nodes > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "component_tree.too_many_nodes",
                "root",
                format!(
                    "Component tree contains {total_nodes} nodes, exceeding the limit of {MAX_LIST_ITEMS}."
                ),
            ));
        }

        violations
    }
}

fn check_text_len(text: &str, path: &str, violations: &mut Vec<ContractViolation>) {
    if text.len() > MAX_TEXT_BYTES {
        violations.push(ContractViolation::new(
            "component_tree.text_too_long",
            path,
            format!("Text field cannot exceed {MAX_TEXT_BYTES} bytes."),
        ));
    }
}

fn check_required_text(text: &str, path: &str, violations: &mut Vec<ContractViolation>) {
    if text.trim().is_empty() {
        violations.push(ContractViolation::new(
            "component_tree.text_empty",
            path,
            "Required text field must not be empty.",
        ));
    } else {
        check_text_len(text, path, violations);
    }
}

fn validate_component_path(entry: &str, path: &str, violations: &mut Vec<ContractViolation>) {
    check_text_len(entry, path, violations);
    for problem in relative_path_problems(entry) {
        match problem {
            RelativePathProblem::Empty => violations.push(ContractViolation::new(
                "component_tree.path_empty",
                path,
                "File path must not be empty.",
            )),
            RelativePathProblem::Whitespace => violations.push(ContractViolation::new(
                "component_tree.path_whitespace",
                path,
                "File path must not have leading or trailing whitespace.",
            )),
            RelativePathProblem::ControlChar => violations.push(ContractViolation::new(
                "component_tree.path_control_char",
                path,
                "File path must not contain control characters.",
            )),
            RelativePathProblem::Traversal => violations.push(ContractViolation::new(
                "component_tree.path_traversal",
                path,
                "File path must not contain `..` traversal segments.",
            )),
            RelativePathProblem::Absolute => violations.push(ContractViolation::new(
                "component_tree.path_absolute",
                path,
                "File path must be repository-relative with no leading slash or drive letter.",
            )),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_node<'a>(
    node: &'a ComponentV1,
    provenance: TreeProvenance,
    allowed_kinds: &[&str],
    depth: usize,
    path: &str,
    total_nodes: &mut usize,
    seen_question_ids: &mut HashSet<&'a str>,
    violations: &mut Vec<ContractViolation>,
) {
    if depth > MAX_COMPONENT_TREE_DEPTH {
        violations.push(ContractViolation::new(
            "component_tree.max_depth_exceeded",
            path,
            format!(
                "Component nesting depth {depth} exceeds maximum depth of {MAX_COMPONENT_TREE_DEPTH}."
            ),
        ));
        return;
    }

    *total_nodes = total_nodes.saturating_add(1);

    if provenance == TreeProvenance::AgentWritten && !allowed_kinds.contains(&node.kind_name()) {
        violations.push(ContractViolation::new(
            "component_tree.kind_not_allowed",
            path,
            format!(
                "Component kind `{}` is not permitted for `agent_written` trees in this profile.",
                node.kind_name()
            ),
        ));
    }

    match node {
        ComponentV1::CheckpointCard {
            title,
            summary,
            tone: _,
            children,
        } => {
            check_required_text(title, &format!("{path}.title"), violations);
            if let Some(text) = summary {
                check_text_len(text, &format!("{path}.summary"), violations);
            }
            if children.len() > MAX_LIST_ITEMS {
                violations.push(ContractViolation::new(
                    "component_tree.list_too_large",
                    format!("{path}.children"),
                    format!("Checkpoint card children cannot exceed {MAX_LIST_ITEMS} items."),
                ));
            }
            for (index, child) in children.iter().enumerate() {
                validate_node(
                    child,
                    provenance,
                    allowed_kinds,
                    depth + 1,
                    &format!("{path}.children[{index}]"),
                    total_nodes,
                    seen_question_ids,
                    violations,
                );
            }
        }
        ComponentV1::CriterionTable { rows } => {
            if rows.len() > MAX_LIST_ITEMS {
                violations.push(ContractViolation::new(
                    "component_tree.list_too_large",
                    format!("{path}.rows"),
                    format!("Criterion table cannot exceed {MAX_LIST_ITEMS} rows."),
                ));
            }
            for (index, row) in rows.iter().enumerate() {
                check_required_text(
                    &row.criterion,
                    &format!("{path}.rows[{index}].criterion"),
                    violations,
                );
                if let Some(note) = &row.note {
                    check_text_len(note, &format!("{path}.rows[{index}].note"), violations);
                }
            }
        }
        ComponentV1::DiffNote {
            file,
            line_start,
            line_end,
            note,
            severity: _,
        } => {
            validate_component_path(file, &format!("{path}.file"), violations);
            check_required_text(note, &format!("{path}.note"), violations);
            if *line_start == 0 {
                violations.push(ContractViolation::new(
                    "component_tree.line_start_zero",
                    format!("{path}.lineStart"),
                    "`lineStart` is 1-based and must be at least 1.",
                ));
            }
            if let Some(end) = line_end
                && end < line_start
            {
                violations.push(ContractViolation::new(
                    "component_tree.line_range_invalid",
                    format!("{path}.lineEnd"),
                    format!(
                        "`lineEnd` ({end}) must be greater than or equal to `lineStart` ({line_start})."
                    ),
                ));
            }
        }
        ComponentV1::Metric { label, value, unit } => {
            check_required_text(label, &format!("{path}.label"), violations);
            check_required_text(value, &format!("{path}.value"), violations);
            if let Some(unit_text) = unit {
                check_text_len(unit_text, &format!("{path}.unit"), violations);
            }
        }
        ComponentV1::Timeline { entries } => {
            if entries.len() > MAX_LIST_ITEMS {
                violations.push(ContractViolation::new(
                    "component_tree.list_too_large",
                    format!("{path}.entries"),
                    format!("Timeline cannot exceed {MAX_LIST_ITEMS} entries."),
                ));
            }
            for (index, entry) in entries.iter().enumerate() {
                check_required_text(
                    &entry.label,
                    &format!("{path}.entries[{index}].label"),
                    violations,
                );
                if let Some(detail) = &entry.detail {
                    check_text_len(
                        detail,
                        &format!("{path}.entries[{index}].detail"),
                        violations,
                    );
                }
            }
        }
        ComponentV1::Callout { tone: _, text } => {
            check_required_text(text, &format!("{path}.text"), violations);
        }
        ComponentV1::FileList { files } => {
            if files.len() > MAX_LIST_ITEMS {
                violations.push(ContractViolation::new(
                    "component_tree.list_too_large",
                    format!("{path}.files"),
                    format!("File list cannot exceed {MAX_LIST_ITEMS} files."),
                ));
            }
            for (index, entry) in files.iter().enumerate() {
                validate_component_path(
                    &entry.path,
                    &format!("{path}.files[{index}].path"),
                    violations,
                );
                if let Some(note) = &entry.note {
                    check_text_len(note, &format!("{path}.files[{index}].note"), violations);
                }
            }
        }
        ComponentV1::QuestionCard {
            question_id,
            prompt,
            options,
            allow_free_text,
        } => {
            let qid_path = format!("{path}.questionId");
            if question_id.trim().is_empty() {
                violations.push(ContractViolation::new(
                    "component_tree.question_id_empty",
                    qid_path,
                    "Question card `questionId` must not be empty.",
                ));
            } else {
                check_text_len(question_id, &qid_path, violations);
                if !seen_question_ids.insert(question_id.as_str()) {
                    violations.push(ContractViolation::new(
                        "component_tree.question_id_duplicate",
                        qid_path,
                        format!("Duplicate `questionId` `{question_id}` in component tree."),
                    ));
                }
            }
            check_required_text(prompt, &format!("{path}.prompt"), violations);
            if options.is_empty() && !*allow_free_text {
                violations.push(ContractViolation::new(
                    "component_tree.question_unanswerable",
                    path,
                    "Question card must provide at least one option or set `allowFreeText = true`.",
                ));
            }
            if options.len() > MAX_LIST_ITEMS {
                violations.push(ContractViolation::new(
                    "component_tree.list_too_large",
                    format!("{path}.options"),
                    format!("Question card cannot exceed {MAX_LIST_ITEMS} options."),
                ));
            }
            let mut option_ids = HashSet::new();
            for (index, option) in options.iter().enumerate() {
                let id_path = format!("{path}.options[{index}].id");
                check_text_len(&option.id, &id_path, violations);
                check_required_text(
                    &option.label,
                    &format!("{path}.options[{index}].label"),
                    violations,
                );
                if option.id.trim().is_empty() {
                    violations.push(ContractViolation::new(
                        "component_tree.question_option_id_empty",
                        id_path,
                        "Question option id must not be empty.",
                    ));
                } else if !option_ids.insert(option.id.as_str()) {
                    violations.push(ContractViolation::new(
                        "component_tree.question_option_id_duplicate",
                        id_path,
                        format!("Duplicate question option id `{}`.", option.id),
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Contract unit tests verify literal JSON fixtures and validation errors."
)]
mod tests {
    use serde_json::{Value, json};

    use crate::validation::{MAX_LIST_ITEMS, MAX_TEXT_BYTES};

    use super::{
        COMPONENT_TREE_SCHEMA_VERSION, ComponentTreeV1, ComponentV1, CriterionRow, CriterionStatus,
        FileChange, FileEntry, MAX_COMPONENT_TREE_DEPTH, QuestionOption, TimelineEntry, Tone,
        TreeProfile, TreeProvenance,
    };

    fn all_eight_component_literals() -> Vec<Value> {
        vec![
            json!({
                "kind": "checkpoint_card",
                "title": "Contract Review",
                "summary": "All schemas compile.",
                "tone": "ok",
                "children": [
                    { "kind": "callout", "tone": "info", "text": "Nested note" }
                ]
            }),
            json!({
                "kind": "criterion_table",
                "rows": [
                    { "criterion": "Strict serde", "status": "pass", "note": "Verified" },
                    { "criterion": "Legacy compat", "status": "not_applicable" }
                ]
            }),
            json!({
                "kind": "diff_note",
                "file": "crates/ikore-contracts/src/lib.rs",
                "lineStart": 10,
                "lineEnd": 14,
                "note": "Exports new modules",
                "severity": "info"
            }),
            json!({
                "kind": "metric",
                "label": "Tests passed",
                "value": "71",
                "unit": "tests"
            }),
            json!({
                "kind": "timeline",
                "entries": [
                    {
                        "label": "Run 1",
                        "detail": "Host check failed",
                        "atUnixMs": 1_700_000_000_000_i64,
                        "state": "warning"
                    }
                ]
            }),
            json!({
                "kind": "callout",
                "tone": "danger",
                "text": "Protected test file edit blocked."
            }),
            json!({
                "kind": "file_list",
                "files": [
                    { "path": "src/validation.rs", "change": "added", "note": "New contract" }
                ]
            }),
            json!({
                "kind": "question_card",
                "questionId": "q-1",
                "prompt": "Continue with round 3?",
                "options": [
                    { "id": "more", "label": "More round" },
                    { "id": "stop", "label": "Stop" }
                ],
                "allowFreeText": true
            }),
        ]
    }

    fn host_tree(root: Vec<ComponentV1>) -> ComponentTreeV1 {
        ComponentTreeV1 {
            schema_version: COMPONENT_TREE_SCHEMA_VERSION,
            provenance: TreeProvenance::Host,
            root,
        }
    }

    fn assert_single_tree_violation(
        tree: &ComponentTreeV1,
        profile: TreeProfile,
        expected_code: &str,
        expected_path: &str,
    ) {
        let violations = tree.validate(profile);
        assert_eq!(
            violations.len(),
            1,
            "expected exactly 1 violation ({expected_code:?}, {expected_path:?}), got {violations:?}"
        );
        assert_eq!(violations[0].code, expected_code);
        assert_eq!(violations[0].path, expected_path);
    }

    fn nested_cards(depth: usize) -> ComponentV1 {
        let mut current = ComponentV1::CheckpointCard {
            title: format!("Level {depth}"),
            summary: None,
            tone: Tone::Info,
            children: Vec::new(),
        };
        for level in (1..depth).rev() {
            current = ComponentV1::CheckpointCard {
                title: format!("Level {level}"),
                summary: None,
                tone: Tone::Info,
                children: vec![current],
            };
        }
        current
    }

    #[test]
    fn all_eight_literal_components_deserialize_validate_and_round_trip() {
        let components: Vec<ComponentV1> = all_eight_component_literals()
            .into_iter()
            .map(|literal| {
                let parsed: ComponentV1 = serde_json::from_value(literal.clone()).unwrap();
                assert_eq!(serde_json::to_value(&parsed).unwrap(), literal);
                parsed
            })
            .collect();
        assert_eq!(components.len(), 8);

        let tree = host_tree(components);
        assert!(tree.validate(TreeProfile::CheckpointReview).is_empty());
        let wire = serde_json::to_value(&tree).unwrap();
        assert_eq!(
            serde_json::from_value::<ComponentTreeV1>(wire).unwrap(),
            tree
        );
    }

    #[test]
    fn unknown_kind_unknown_fields_and_disallowed_children_are_rejected() {
        assert!(
            serde_json::from_value::<ComponentV1>(json!({
                "kind": "raw_html",
                "html": "<b>no</b>"
            }))
            .is_err()
        );

        for mut literal in all_eight_component_literals() {
            literal
                .as_object_mut()
                .unwrap()
                .insert("extraField".to_owned(), json!(true));
            assert!(
                serde_json::from_value::<ComponentV1>(literal.clone()).is_err(),
                "accepted extra field on {literal}"
            );
        }

        assert!(
            serde_json::from_value::<ComponentV1>(json!({
                "kind": "callout",
                "tone": "info",
                "text": "hello",
                "children": []
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<ComponentV1>(json!({
                "kind": "metric",
                "label": "a",
                "value": "1",
                "children": []
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<ComponentTreeV1>(json!({
                "schemaVersion": 1,
                "provenance": "host",
                "root": [],
                "extra": 1
            }))
            .is_err()
        );
    }

    #[test]
    fn profiles_restrict_agent_written_trees_while_host_allows_all_eight() {
        let question_card: ComponentV1 = serde_json::from_value(json!({
            "kind": "question_card",
            "questionId": "q-1",
            "prompt": "Proceed?",
            "options": [{ "id": "yes", "label": "Yes" }],
            "allowFreeText": false
        }))
        .unwrap();

        let agent_tree = ComponentTreeV1 {
            schema_version: COMPONENT_TREE_SCHEMA_VERSION,
            provenance: TreeProvenance::AgentWritten,
            root: vec![question_card.clone()],
        };
        assert_single_tree_violation(
            &agent_tree,
            TreeProfile::CheckpointReview,
            "component_tree.kind_not_allowed",
            "root[0]",
        );
        assert!(agent_tree.validate(TreeProfile::QuestionPrompt).is_empty());

        let host = host_tree(vec![question_card]);
        assert!(host.validate(TreeProfile::CheckpointReview).is_empty());

        let metric_tree = ComponentTreeV1 {
            schema_version: COMPONENT_TREE_SCHEMA_VERSION,
            provenance: TreeProvenance::AgentWritten,
            root: vec![ComponentV1::Metric {
                label: "Summary".to_owned(),
                value: "3 files changed".to_owned(),
                unit: None,
            }],
        };
        assert!(metric_tree.validate(TreeProfile::OneLineSummary).is_empty());

        let callout_tree = ComponentTreeV1 {
            schema_version: COMPONENT_TREE_SCHEMA_VERSION,
            provenance: TreeProvenance::AgentWritten,
            root: vec![ComponentV1::Callout {
                tone: Tone::Info,
                text: "Not a metric".to_owned(),
            }],
        };
        assert_single_tree_violation(
            &callout_tree,
            TreeProfile::OneLineSummary,
            "component_tree.kind_not_allowed",
            "root[0]",
        );
    }

    #[test]
    fn nesting_depth_accepts_eight_rejects_nine_and_stops_descending_at_forty() {
        assert_eq!(MAX_COMPONENT_TREE_DEPTH, 8);
        let depth_8 = ComponentTreeV1 {
            schema_version: COMPONENT_TREE_SCHEMA_VERSION,
            provenance: TreeProvenance::AgentWritten,
            root: vec![nested_cards(MAX_COMPONENT_TREE_DEPTH)],
        };
        assert!(depth_8.validate(TreeProfile::CheckpointReview).is_empty());

        let expected_depth_9_path = "root[0].children[0].children[0].children[0].children[0].children[0].children[0].children[0].children[0]";

        let depth_9 = ComponentTreeV1 {
            schema_version: COMPONENT_TREE_SCHEMA_VERSION,
            provenance: TreeProvenance::AgentWritten,
            root: vec![nested_cards(MAX_COMPONENT_TREE_DEPTH + 1)],
        };
        assert_single_tree_violation(
            &depth_9,
            TreeProfile::CheckpointReview,
            "component_tree.max_depth_exceeded",
            expected_depth_9_path,
        );

        // 40-level tree must stop at depth 9 and emit exactly 1 violation (C9.1).
        let depth_40 = ComponentTreeV1 {
            schema_version: COMPONENT_TREE_SCHEMA_VERSION,
            provenance: TreeProvenance::AgentWritten,
            root: vec![nested_cards(40)],
        };
        assert_single_tree_violation(
            &depth_40,
            TreeProfile::CheckpointReview,
            "component_tree.max_depth_exceeded",
            expected_depth_9_path,
        );
    }

    #[test]
    fn required_text_fields_reject_empty_strings() {
        let cases: Vec<(ComponentV1, TreeProfile, &str)> = vec![
            (
                ComponentV1::CheckpointCard {
                    title: "   ".to_owned(),
                    summary: None,
                    tone: Tone::Info,
                    children: Vec::new(),
                },
                TreeProfile::CheckpointReview,
                "root[0].title",
            ),
            (
                ComponentV1::CriterionTable {
                    rows: vec![CriterionRow {
                        criterion: "".to_owned(),
                        status: CriterionStatus::Pass,
                        note: None,
                    }],
                },
                TreeProfile::CheckpointReview,
                "root[0].rows[0].criterion",
            ),
            (
                ComponentV1::DiffNote {
                    file: "src/lib.rs".to_owned(),
                    line_start: 1,
                    line_end: None,
                    note: "   ".to_owned(),
                    severity: Tone::Info,
                },
                TreeProfile::CheckpointReview,
                "root[0].note",
            ),
            (
                ComponentV1::Metric {
                    label: " ".to_owned(),
                    value: "10".to_owned(),
                    unit: None,
                },
                TreeProfile::CheckpointReview,
                "root[0].label",
            ),
            (
                ComponentV1::Metric {
                    label: "Tests".to_owned(),
                    value: "".to_owned(),
                    unit: None,
                },
                TreeProfile::CheckpointReview,
                "root[0].value",
            ),
            (
                ComponentV1::Timeline {
                    entries: vec![TimelineEntry {
                        label: "  ".to_owned(),
                        detail: None,
                        at_unix_ms: None,
                        state: Tone::Ok,
                    }],
                },
                TreeProfile::CheckpointReview,
                "root[0].entries[0].label",
            ),
            (
                ComponentV1::Callout {
                    tone: Tone::Warning,
                    text: "   ".to_owned(),
                },
                TreeProfile::CheckpointReview,
                "root[0].text",
            ),
            (
                ComponentV1::QuestionCard {
                    question_id: "q-1".to_owned(),
                    prompt: "  ".to_owned(),
                    options: vec![QuestionOption {
                        id: "a".to_owned(),
                        label: "Yes".to_owned(),
                    }],
                    allow_free_text: false,
                },
                TreeProfile::QuestionPrompt,
                "root[0].prompt",
            ),
            (
                ComponentV1::QuestionCard {
                    question_id: "q-1".to_owned(),
                    prompt: "Choose".to_owned(),
                    options: vec![QuestionOption {
                        id: "a".to_owned(),
                        label: "   ".to_owned(),
                    }],
                    allow_free_text: false,
                },
                TreeProfile::QuestionPrompt,
                "root[0].options[0].label",
            ),
        ];

        for (component, profile, expected_path) in cases {
            assert_single_tree_violation(
                &host_tree(vec![component]),
                profile,
                "component_tree.text_empty",
                expected_path,
            );
        }
    }

    #[test]
    fn question_card_checks_empty_id_duplicate_id_unanswerable_and_option_ids() {
        let empty_qid = host_tree(vec![ComponentV1::QuestionCard {
            question_id: "  ".to_owned(),
            prompt: "Proceed?".to_owned(),
            options: vec![QuestionOption {
                id: "yes".to_owned(),
                label: "Yes".to_owned(),
            }],
            allow_free_text: false,
        }]);
        assert_single_tree_violation(
            &empty_qid,
            TreeProfile::QuestionPrompt,
            "component_tree.question_id_empty",
            "root[0].questionId",
        );

        let unanswerable = host_tree(vec![ComponentV1::QuestionCard {
            question_id: "q-empty".to_owned(),
            prompt: "What next?".to_owned(),
            options: Vec::new(),
            allow_free_text: false,
        }]);
        assert_single_tree_violation(
            &unanswerable,
            TreeProfile::QuestionPrompt,
            "component_tree.question_unanswerable",
            "root[0]",
        );

        // Duplicate question_id across nested cards anywhere in the tree.
        let dup_qid_across_tree = host_tree(vec![
            ComponentV1::QuestionCard {
                question_id: "q-shared".to_owned(),
                prompt: "First question?".to_owned(),
                options: Vec::new(),
                allow_free_text: true,
            },
            ComponentV1::CheckpointCard {
                title: "Nested".to_owned(),
                summary: None,
                tone: Tone::Info,
                children: vec![ComponentV1::QuestionCard {
                    question_id: "q-shared".to_owned(),
                    prompt: "Second question?".to_owned(),
                    options: Vec::new(),
                    allow_free_text: true,
                }],
            },
        ]);
        assert_single_tree_violation(
            &dup_qid_across_tree,
            TreeProfile::QuestionPrompt,
            "component_tree.question_id_duplicate",
            "root[1].children[0].questionId",
        );

        let empty_opt_id = host_tree(vec![ComponentV1::QuestionCard {
            question_id: "q-opt".to_owned(),
            prompt: "Pick one".to_owned(),
            options: vec![QuestionOption {
                id: "  ".to_owned(),
                label: "Option A".to_owned(),
            }],
            allow_free_text: false,
        }]);
        assert_single_tree_violation(
            &empty_opt_id,
            TreeProfile::QuestionPrompt,
            "component_tree.question_option_id_empty",
            "root[0].options[0].id",
        );

        let dup_opt_id = host_tree(vec![ComponentV1::QuestionCard {
            question_id: "q-dup".to_owned(),
            prompt: "Pick one".to_owned(),
            options: vec![
                QuestionOption {
                    id: "same".to_owned(),
                    label: "Option A".to_owned(),
                },
                QuestionOption {
                    id: "same".to_owned(),
                    label: "Option B".to_owned(),
                },
            ],
            allow_free_text: false,
        }]);
        assert_single_tree_violation(
            &dup_opt_id,
            TreeProfile::QuestionPrompt,
            "component_tree.question_option_id_duplicate",
            "root[0].options[1].id",
        );
    }

    #[test]
    fn diff_note_and_file_list_paths_enforce_relative_path_rules_and_line_start() {
        let path_cases = [
            ("", "component_tree.path_empty"),
            (" src/lib.rs", "component_tree.path_whitespace"),
            ("src/\nlib.rs", "component_tree.path_control_char"),
            ("../secret.txt", "component_tree.path_traversal"),
            (r"C:\Windows\win.ini", "component_tree.path_absolute"),
        ];
        for (bad_path, expected_code) in path_cases {
            let diff_tree = host_tree(vec![ComponentV1::DiffNote {
                file: bad_path.to_owned(),
                line_start: 1,
                line_end: None,
                note: "Check this".to_owned(),
                severity: Tone::Warning,
            }]);
            assert_single_tree_violation(
                &diff_tree,
                TreeProfile::CheckpointReview,
                expected_code,
                "root[0].file",
            );

            let file_list_tree = host_tree(vec![ComponentV1::FileList {
                files: vec![FileEntry {
                    path: bad_path.to_owned(),
                    change: Some(FileChange::Modified),
                    note: None,
                }],
            }]);
            assert_single_tree_violation(
                &file_list_tree,
                TreeProfile::CheckpointReview,
                expected_code,
                "root[0].files[0].path",
            );
        }

        // Valid `a..b` path passes.
        let double_dot_name = host_tree(vec![ComponentV1::DiffNote {
            file: "crates/a..b/src/lib.rs".to_owned(),
            line_start: 1,
            line_end: Some(1),
            note: "Valid segment name".to_owned(),
            severity: Tone::Info,
        }]);
        assert!(
            double_dot_name
                .validate(TreeProfile::CheckpointReview)
                .is_empty()
        );

        let line_start_zero = host_tree(vec![ComponentV1::DiffNote {
            file: "src/lib.rs".to_owned(),
            line_start: 0,
            line_end: Some(5),
            note: "Zero line".to_owned(),
            severity: Tone::Warning,
        }]);
        assert_single_tree_violation(
            &line_start_zero,
            TreeProfile::CheckpointReview,
            "component_tree.line_start_zero",
            "root[0].lineStart",
        );

        let bad_range = host_tree(vec![ComponentV1::DiffNote {
            file: "src/lib.rs".to_owned(),
            line_start: 20,
            line_end: Some(10),
            note: "Reversed range".to_owned(),
            severity: Tone::Warning,
        }]);
        assert_single_tree_violation(
            &bad_range,
            TreeProfile::CheckpointReview,
            "component_tree.line_range_invalid",
            "root[0].lineEnd",
        );
    }

    #[test]
    fn schema_version_text_and_list_node_bounds_are_enforced() {
        let bad_version = ComponentTreeV1 {
            schema_version: 2,
            provenance: TreeProvenance::Host,
            root: Vec::new(),
        };
        assert_single_tree_violation(
            &bad_version,
            TreeProfile::CheckpointReview,
            "component_tree.schema_version_unsupported",
            "schemaVersion",
        );

        let oversized_text = host_tree(vec![ComponentV1::Callout {
            tone: Tone::Info,
            text: "x".repeat(MAX_TEXT_BYTES + 1),
        }]);
        assert_single_tree_violation(
            &oversized_text,
            TreeProfile::CheckpointReview,
            "component_tree.text_too_long",
            "root[0].text",
        );

        let oversized_rows = host_tree(vec![ComponentV1::CriterionTable {
            rows: (0..=MAX_LIST_ITEMS)
                .map(|i| CriterionRow {
                    criterion: format!("Criterion {i}"),
                    status: CriterionStatus::Pass,
                    note: None,
                })
                .collect(),
        }]);
        assert_single_tree_violation(
            &oversized_rows,
            TreeProfile::CheckpointReview,
            "component_tree.list_too_large",
            "root[0].rows",
        );

        // 1 parent + 256 children = 257 nodes (> 256).
        let too_many_nodes = host_tree(vec![ComponentV1::CheckpointCard {
            title: "Root".to_owned(),
            summary: None,
            tone: Tone::Info,
            children: (0..MAX_LIST_ITEMS)
                .map(|i| ComponentV1::Callout {
                    tone: Tone::Info,
                    text: format!("Note {i}"),
                })
                .collect(),
        }]);
        assert_single_tree_violation(
            &too_many_nodes,
            TreeProfile::CheckpointReview,
            "component_tree.too_many_nodes",
            "root",
        );
    }
}
