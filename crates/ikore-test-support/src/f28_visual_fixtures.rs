//! Deterministic offline fixture helpers for Feature 28 Layer 4 tests (`F28-C4-D01`).
//!
//! Seeds isolated SQLite `runtime_settings` UI preferences and multi-project sample records
//! without touching `%APPDATA%\com.ikore.desktop\ikore.db` or calling any real LLM provider.

use ikore_core::persistence_service::{
    PersistenceService, Project, ProjectSessions, SessionEntry, SessionKind, SessionState,
};

/// Builds a deterministic three-project, multi-state session fixture covering every priority
/// tier in the v4 Projects sidebar (`NeedsYou`, `Failed`, `Running`, `WaitingQuota`,
/// `Unconfirmed`, `Queued`, `Cancelled`, `Completed`).
pub fn f28_shell_projects_fixture() -> Vec<ProjectSessions> {
    vec![
        ProjectSessions {
            project: Project {
                id: "fixture-proj-core".into(),
                name: "ikore-desktop".into(),
                workspace_path: "C:/offline-fixture/ikore-desktop".into(),
                is_archived: false,
                created_at: "2026-12-01T10:00:00Z".into(),
                updated_at: "2026-12-21T11:50:00Z".into(),
                last_opened_at: Some("2026-12-21T11:50:00Z".into()),
            },
            state: SessionState::Waiting,
            sessions: vec![
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-needs".into(),
                    title: "Checkpoint review #43".into(),
                    detail: "review".into(),
                    state: SessionState::Waiting,
                    pinned: true,
                    updated_at: "2m ago".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-failed".into(),
                    title: "Strict YAML check #41".into(),
                    detail: "test".into(),
                    state: SessionState::Failed,
                    pinned: false,
                    updated_at: "14m ago".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-running".into(),
                    title: "Zoom choreography #42".into(),
                    detail: "code".into(),
                    state: SessionState::Running,
                    pinned: false,
                    updated_at: "12m".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-quota".into(),
                    title: "Long docs scan #40".into(),
                    detail: "waiting quota".into(),
                    state: SessionState::Waiting,
                    pinned: false,
                    updated_at: "22m ago".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-cancelled".into(),
                    title: "Old spike #39".into(),
                    detail: "cancelled".into(),
                    state: SessionState::Done,
                    pinned: false,
                    updated_at: "1h ago".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-done".into(),
                    title: "Icon set unification #38".into(),
                    detail: "done".into(),
                    state: SessionState::Done,
                    pinned: false,
                    updated_at: "3h ago".into(),
                },
            ],
        },
        ProjectSessions {
            project: Project {
                id: "fixture-proj-api".into(),
                name: "payments-api".into(),
                workspace_path: "C:/offline-fixture/payments-api".into(),
                is_archived: false,
                created_at: "2026-11-10T09:00:00Z".into(),
                updated_at: "2026-12-21T09:00:00Z".into(),
                last_opened_at: None,
            },
            state: SessionState::Running,
            sessions: vec![SessionEntry {
                kind: SessionKind::Pulsation,
                id: "exec-api-1".into(),
                title: "Webhook retry #14".into(),
                detail: "code".into(),
                state: SessionState::Running,
                pinned: false,
                updated_at: "6m".into(),
            }],
        },
        ProjectSessions {
            project: Project {
                id: "fixture-proj-docs".into(),
                name: "docs-portal".into(),
                workspace_path: "C:/offline-fixture/docs-portal".into(),
                is_archived: false,
                created_at: "2026-10-02T08:00:00Z".into(),
                updated_at: "2026-12-20T18:00:00Z".into(),
                last_opened_at: None,
            },
            state: SessionState::Done,
            sessions: vec![SessionEntry {
                kind: SessionKind::Pulsation,
                id: "exec-docs-1".into(),
                title: "Changelog update #7".into(),
                detail: "done".into(),
                state: SessionState::Done,
                pinned: false,
                updated_at: "1d ago".into(),
            }],
        },
    ]
}

/// Persists UI appearance & motion preferences into an isolated `PersistenceService`.
pub fn seed_ui_preferences(
    persistence: &PersistenceService,
    theme: &str,
    reduced_motion: bool,
) -> Result<(), String> {
    persistence
        .set_ui_preference("ui.theme", theme)
        .map_err(|e| e.to_string())?;
    persistence
        .set_ui_preference(
            "ui.reduced_motion",
            if reduced_motion { "true" } else { "false" },
        )
        .map_err(|e| e.to_string())
}

/// Persists local-only 4B grid/canvas layout (`N182`) and personal Skills Chest (`4B` §4.1)
/// into an isolated `PersistenceService` without writing anything into repository YAML.
pub fn seed_pipelines_4b_local_preferences(
    persistence: &PersistenceService,
    project_id: &str,
) -> Result<(), String> {
    persistence
        .set_ui_preference(
            &format!("ui.pipelines_layout.{project_id}"),
            r#"{"tileCells":{"create-feature":[0,0],"implementation":[1,0],"release-audit":[2,0],"bugfix":[0,1],"docs-sync":[1,1],"drawing:architecture":[2,1]},"nodePositions":{}}"#,
        )
        .map_err(|e| e.to_string())?;
    persistence
        .set_ui_preference(
            "ui.skills_chest.v1",
            r#"{"skills":[{"id":"fixture-skill-1","name":"Strict diff checklist","body":"Inspect modified contracts and verify zero unrelated file edits.","updatedAt":"2026-12-21T00:00:00Z"}]}"#,
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CoreTestHarness;

    #[test]
    fn ui_preferences_round_trip_and_reject_non_ui_keys() {
        let harness = CoreTestHarness::new();
        let core = harness.core();
        let persistence = core.persistence();
        seed_ui_preferences(persistence, "light", true).unwrap();
        assert_eq!(
            persistence
                .get_ui_preference("ui.theme")
                .unwrap()
                .as_deref(),
            Some("light")
        );
        assert_eq!(
            persistence
                .get_ui_preference("ui.reduced_motion")
                .unwrap()
                .as_deref(),
            Some("true")
        );
        // Guard against clobbering internal runtime_settings keys.
        assert!(
            persistence
                .set_ui_preference("agent_provider", "bad")
                .is_err()
        );
        assert!(persistence.get_ui_preference("agent_provider").is_err());
    }
}
