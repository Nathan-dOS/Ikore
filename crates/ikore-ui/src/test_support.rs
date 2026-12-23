use gpui::{AppContext as _, Entity, TestAppContext};
use ikore_test_support::CoreTestHarness;

use crate::AppModel;

pub(crate) struct GpuiTestHarness {
    core: CoreTestHarness,
}

impl GpuiTestHarness {
    pub(crate) fn new() -> Self {
        Self {
            core: CoreTestHarness::new(),
        }
    }

    pub(crate) fn mount(&self, cx: &mut TestAppContext) -> Entity<AppModel> {
        let core = self.core.core();
        cx.new(|cx| AppModel::new(core, cx))
    }

    pub(crate) fn data_dir(&self) -> &std::path::Path {
        self.core.data_dir()
    }

    pub(crate) fn core(&self) -> std::sync::Arc<ikore_core::AppCore> {
        self.core.core()
    }

    pub(crate) fn workspace_dir(&self) -> &std::path::Path {
        self.core.workspace_dir()
    }
}

/// A blocking finding of `revision` against one delivered decision.
pub(crate) fn blocking_finding(
    feature: &str,
    revision: u64,
) -> ikore_core::feature_forge::preflight::PreflightFinding {
    use ikore_core::feature_forge::preflight::*;
    PreflightFinding {
        id: "finding".into(),
        feature_id: feature.into(),
        feature_revision: revision,
        inputs: DecisionInputs {
            state: DecisionInputsState::Loaded,
            files: vec![DecisionFile {
                handle: Some("decision_1".into()),
                path: "observatory/decisions/a-native.md".into(),
                state: DecisionFileState::Loaded,
                sha256: Some("digest".into()),
                bytes: 64,
                content: None,
            }],
            omitted: vec![],
            note: None,
        },
        inputs_sha256: "digest".into(),
        conflicts: vec![ArchitectureConflict {
            decision_ref: "decision_1".into(),
            conflict: "The feature adds an Electron helper process.".into(),
            severity: ConflictSeverity::Blocking,
        }],
        blocking: 1,
        can_explain: true,
        resolution: PreflightResolution::Pending,
        reason: None,
        proposal_feature_id: None,
        created_at: "2026-10-25T12:00:00Z".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn mounts_app_model_with_an_isolated_core(cx: &mut TestAppContext) {
        let harness = GpuiTestHarness::new();
        let model = harness.mount(cx);
        cx.run_until_parked();

        assert!(
            harness
                .data_dir()
                .join(ikore_core::app_names::DATABASE_FILE_NAME)
                .is_file()
        );
        cx.read(|cx| {
            assert_eq!(model.read(cx).active_view(), crate::AppView::Home);
        });
    }
}
