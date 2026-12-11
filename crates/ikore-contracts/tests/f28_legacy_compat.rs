#![allow(
    clippy::unwrap_used,
    reason = "Legacy compatibility fixtures assert exact round-trip fidelity of frozen JSON payloads."
)]

use ikore_contracts::custom_pipeline::{
    CanonicalPipelineRole, PipelineStep, RETIRED_RECONCILER_WARNING,
    definition_retired_role_warning, parse_definition,
};
use serde_json::Value;

/// Frozen literal generated from current `CustomPipelineDefinitionV1` code covering
/// `agent` (with Sky grant), `gate`, `host_tool`, and `canonical` (`documentation_reconciler`)
/// steps under a `manual` trigger.
const LEGACY_FULL_MANUAL_JSON: &str = r#"{
  "schemaVersion": 1,
  "trigger": {
    "kind": "manual"
  },
  "steps": [
    {
      "kind": "agent",
      "id": "review-code",
      "label": "Code reviewer",
      "agent": {
        "transport": "cli",
        "backend": "codex",
        "model": "gpt-5",
        "modelProfile": "balanced",
        "thinkingLevel": "medium",
        "apiRouteId": null
      },
      "instructions": "Inspect the diff and report blocking findings.",
      "output": "verdict",
      "sky": {
        "searchTypes": [
          "feature",
          "symbol",
          "path"
        ],
        "readStar": true,
        "proposeStarKinds": [],
        "deleteStarKinds": [],
        "structureTypes": [],
        "queryLimit": 3,
        "proposalLimit": 12
      }
    },
    {
      "kind": "gate",
      "id": "human-gate",
      "label": "Approve changes",
      "prompt": "Review the findings before proceeding."
    },
    {
      "kind": "host_tool",
      "id": "git-commit",
      "label": "Commit work",
      "tool": "git.commit"
    },
    {
      "kind": "canonical",
      "id": "legacy-reconciler",
      "label": "Docs reconciler",
      "role": "documentation_reconciler",
      "instructionsAppend": "Keep historical notes readable."
    }
  ]
}"#;

/// Frozen literal generated from current `CustomPipelineDefinitionV1` code covering
/// a `default_event` trigger (`stage_passed` on `Code`).
const LEGACY_DEFAULT_EVENT_JSON: &str = r#"{
  "schemaVersion": 1,
  "trigger": {
    "kind": "default_event",
    "event": "stage_passed",
    "stage": "Code"
  },
  "steps": [
    {
      "kind": "canonical",
      "id": "visualizer",
      "label": "Visualizer",
      "role": "visualizer",
      "instructionsAppend": ""
    }
  ]
}"#;

/// Frozen literal generated from current `CustomPipelineDefinitionV1` code covering
/// a `domain_event` trigger (`checkpoint_ready` on `Test`).
const LEGACY_DOMAIN_EVENT_JSON: &str = r#"{
  "schemaVersion": 1,
  "trigger": {
    "kind": "domain_event",
    "event": "checkpoint_ready",
    "stage": "Test"
  },
  "steps": [
    {
      "kind": "canonical",
      "id": "notes",
      "label": "Notes scribe",
      "role": "notes_scribe",
      "instructionsAppend": ""
    }
  ]
}"#;

#[test]
fn legacy_full_manual_definition_with_retired_reconciler_parses_and_reproduces_exact_json() {
    let expected: Value = serde_json::from_str(LEGACY_FULL_MANUAL_JSON).unwrap();
    let parsed = parse_definition(LEGACY_FULL_MANUAL_JSON).unwrap();

    assert_eq!(parsed.steps.len(), 4);
    assert_eq!(parsed.steps[0].kind(), "agent");
    assert_eq!(parsed.steps[1].kind(), "gate");
    assert_eq!(parsed.steps[2].kind(), "host_tool");
    assert_eq!(parsed.steps[3].kind(), "canonical");
    assert!(matches!(
        &parsed.steps[3],
        PipelineStep::Canonical(step) if step.role == CanonicalPipelineRole::DocumentationReconciler
    ));
    assert_eq!(
        definition_retired_role_warning(&parsed),
        Some(RETIRED_RECONCILER_WARNING)
    );
    assert_eq!(serde_json::to_value(&parsed).unwrap(), expected);
}

#[test]
fn legacy_default_event_and_domain_event_definitions_parse_and_reproduce_exact_json() {
    for raw in [LEGACY_DEFAULT_EVENT_JSON, LEGACY_DOMAIN_EVENT_JSON] {
        let expected: Value = serde_json::from_str(raw).unwrap();
        let parsed = parse_definition(raw).unwrap();
        assert_eq!(definition_retired_role_warning(&parsed), None);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), expected);
    }
}
