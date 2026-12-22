//! The UI preferences of the shell in an isolated database (`F28-C4-D01`). The sample projects and
//! runs of the visual tests live with the interface, in `ikore-ui`'s `pipelines_v4::demo`.

use ikore_core::persistence_service::PersistenceService;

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
