//! The checkpoint that waits in the demonstration, in the review the app has: the demonstration
//! shows the panel the developer will use, and not a picture of it. It decides nothing, because
//! there is no host behind it.

use gpui::Context;
use ikore_core::orchestration::PublicationState;
use ikore_core::orchestration::composition::{CheckStatus, Verdict};
use ikore_core::orchestration::review_brief::{
    BriefCheck, BriefPublication, BriefVerdict, IntegratorVisual, JudgementItem, JudgementKind,
    ReviewBrief, StageVisual,
};
use ikore_core::persistence_service::{
    HitlCheckpoint, HitlReviewDocument, Pulsation, PulsationStage, PulsationStatus,
};

use super::demo::WAITING;
use crate::app_model::AppModel;

const TASK: &str = "4b8e0c62-3d1f-4a77-9b25-6c0e8f2a9d14";

fn brief() -> ReviewBrief {
    let verdict = |id: &str, text: &str, verdict, explanation: &str| BriefVerdict {
        task_id: TASK.into(),
        criterion_id: id.into(),
        description: text.into(),
        task_title: "Interface fix with a test".into(),
        verdict,
        checks: vec!["tests".into()],
        explanation: explanation.into(),
    };
    let file = |path: &str, stage| BriefPublication {
        path: path.into(),
        stage,
        state: PublicationState::Applied,
    };
    ReviewBrief {
        stage: PulsationStage::Integrator,
        next_stage: None,
        objective: Some("Keep the order of the logs when a run is resumed.".into()),
        counts: vec![
            "3 criteria · 2 supported, 1 unverified".into(),
            "1 host check · passed".into(),
            "2 files · published".into(),
        ],
        revision: None,
        judgement: vec![JudgementItem {
            kind: JudgementKind::Unverified,
            label: "AC-3".into(),
            text: "The scroll stays where it was when the run is resumed.".into(),
            detail: Some("No test covers it. Look at it on the screen before you approve.".into()),
            refs: vec!["crates/ikore-ui/src/logs_view.rs".into()],
        }],
        verified: vec![
            "Every file stayed inside what the plan allows.".into(),
            "226 tests ran on this version, and every one passed.".into(),
        ],
        visual: StageVisual::Integrator(IntegratorVisual {
            verdicts: vec![
                verdict(
                    "AC-1",
                    "The lines of a resumed run follow the ones before it.",
                    Verdict::Supported,
                    "The run keeps its last sequence, and a test resumes one in the middle.",
                ),
                verdict(
                    "AC-2",
                    "A run that was not resumed reads as it did.",
                    Verdict::Supported,
                    "The tests that existed did not change, and they pass.",
                ),
                verdict(
                    "AC-3",
                    "The scroll stays where it was when the run is resumed.",
                    Verdict::Unverified,
                    "Nothing the reviewer saw shows it.",
                ),
            ],
            blockers: Vec::new(),
            checks: vec![BriefCheck {
                check_ref: "tests".into(),
                required: true,
                status: CheckStatus::Passed,
                receipt: None,
            }],
            publications: vec![
                file(
                    "crates/ikore-core/src/pipeline/run.rs",
                    PulsationStage::Code,
                ),
                file("crates/ikore-ui/src/logs_view.rs", PulsationStage::Code),
            ],
        }),
    }
}

fn opinion() -> HitlReviewDocument {
    HitlReviewDocument {
        artifact_id: "opinion".into(),
        name: "Opinion".into(),
        kind: "stage_output".into(),
        relative_path: Some("review.md".into()),
        content: "# Approved with 1 reservation\n\n\
                  The change does what was asked, in 2 files. The security review found nothing.\n\n\
                  - `run.rs` keeps the last sequence of the run.\n\
                  - `logs_view.rs` reads from it.\n\n\
                  **Reservation:** no test covers the scroll of the logs."
            .into(),
    }
}

/// Puts the checkpoint of [`WAITING`] in the review of the app.
pub(crate) fn seed(model: &mut AppModel, cx: &mut Context<AppModel>) {
    let state = &model.pulsations_v4;
    let Some(run) = state.pulses.run_by_id(WAITING) else {
        return;
    };
    let run = &state.pulses.runs[run].data;
    let at = chrono::DateTime::from_timestamp_millis(run.start_ms).unwrap_or_default();
    let pulsation = Pulsation {
        terminal_reason: None,
        id: WAITING.into(),
        project_id: state.project_id.clone().unwrap_or_default(),
        feature_name: run.title.clone().unwrap_or_default(),
        stage: PulsationStage::Integrator,
        status: PulsationStatus::Checkpoint,
        created_at: at.to_rfc3339(),
        updated_at: at.to_rfc3339(),
    };
    let checkpoint = HitlCheckpoint {
        pulsation_id: WAITING.into(),
        checkpoint_id: "demonstration".into(),
        state_version: 1,
    };
    model.pulsations.update(cx, |state, _| {
        let hitl = &mut state.hitl;
        hitl.load_checkpoint(Some(&pulsation), Some(checkpoint));
        if let Some((generation, checkpoint)) = hitl.begin_documents() {
            hitl.finish_documents(generation, &checkpoint, Ok(vec![opinion()]));
            hitl.finish_brief(generation, &checkpoint, Ok(Some(brief())));
        }
        state.pulsations = vec![pulsation];
        state.active_pulsation_id = Some(WAITING.into());
    });
}

/// The checkpoint was decided: nothing waits any more.
pub(crate) fn decided(model: &mut AppModel, cx: &mut Context<AppModel>) {
    model.pulsations.update(cx, |state, _| {
        state.hitl.load_checkpoint(None, None);
        for pulsation in &mut state.pulsations {
            pulsation.status = PulsationStatus::Running;
        }
    });
}
