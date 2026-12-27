//! What the developer does in the Forge. Every one is a command of the core, which judges it
//! again: the screen never decides that something may happen, it only says so beforehand. The
//! demonstration plays the same acts on its own copy (`demo`).

use std::sync::Arc;

use gpui::Context;
use ikore_contracts::forge::{ApproveRuptureV1, DependencyDirectionV1};
use ikore_contracts::loop_contract::LoopExhaustedAction;
use ikore_core::AppCore;
use ikore_core::feature_forge::{
    CompletionReceipt, CreatePulsationFromTasksRequest, FeatureForgeService, TaskSelection,
    TaskService, Wave,
};
use ikore_core::persistence_service::{
    CardDecision, CheckpointOutcome, CreationSeed, CreationStep, ForgeReading, LoopActionOutcome,
    PersistenceServiceError, PlanChoice, ReadyAction,
};

use super::Place;
use crate::app_model::{AppModel, AppView};
use crate::session::HeaderNoticeKind;

#[derive(Debug, Clone)]
pub(crate) enum Act {
    /// The first words of a creation, from the developer or from a note (`N244`).
    Begin {
        text: String,
        note: Option<String>,
    },
    Answer {
        checkpoint: String,
        position: usize,
        text: Option<String>,
    },
    /// The answers to cards of the plan, all at once when they are accepted together.
    Cards {
        creation: String,
        version: u32,
        cards: Vec<String>,
        decision: CardDecision,
        note: Option<String>,
    },
    /// Accepts the plan, or asks for another one when a card or a note says what to change.
    AnswerPlan {
        creation: String,
        version: u32,
        note: Option<String>,
    },
    /// After the automatic rounds: one more, or go on with the warnings (`N218`).
    MoreRound {
        execution: String,
        agent: String,
    },
    WithWarnings {
        creation: String,
    },
    MoreBalance {
        creation: String,
    },
    Resume {
        execution: String,
    },
    Stop {
        creation: String,
    },
    /// A stopped creation begins again with the same words.
    BeginAgain {
        feature: String,
        text: String,
    },
    FlagAssumption {
        creation: String,
        assumption: String,
        flagged: bool,
    },
    FlagCheck {
        creation: String,
        version: u32,
        item: String,
        flagged: bool,
        answer: Option<String>,
    },
    Grade {
        creation: String,
        version: u32,
        grades: (u8, u8, u8),
    },
    Approve {
        creation: String,
        brief: u32,
        plan: u32,
    },
    Archive {
        creation: Option<String>,
        feature: String,
        reason: String,
    },
    Dependency {
        creation: String,
        feature: String,
        direction: DependencyDirectionV1,
        accept: bool,
    },
    SuggestWave {
        creation: String,
    },
    ChooseWave {
        creation: String,
        wave: Wave,
    },
    Finish {
        creation: String,
        implement: bool,
        /// Another one begins right after.
        another: bool,
    },
    /// Goes back to a step with something to change: its agents work again.
    Change {
        creation: String,
        step: CreationStep,
        note: String,
        /// A flagged assumption these words answer.
        settles: Option<String>,
    },
    UsePlan {
        creation: String,
        choice: PlanChoice,
    },
    /// "Break on purpose": Compass writes an alternative and Sextant compares (`N285`).
    Analyse {
        creation: String,
        assessment: u32,
        rule: String,
    },
    NotAConflict {
        creation: String,
        assessment: u32,
        rule: String,
        reason: String,
    },
    Break {
        creation: String,
        request: Box<ApproveRuptureV1>,
    },
    LoadProject {
        creation: String,
        load: bool,
    },
    Place {
        feature: String,
        wave: Option<Wave>,
        before: Option<String>,
    },
    Evidence {
        feature: String,
        revision: u64,
        criterion: String,
    },
    Complete {
        feature: String,
        revision: u64,
        /// The reason, and the criteria that lack a proof.
        reason: Option<(String, Vec<String>)>,
    },
    Correct {
        feature: String,
        revision: u64,
        missing: Vec<String>,
    },
    Implement {
        title: String,
        tasks: Vec<(String, u64)>,
        /// Features that go in Now first.
        entering: Vec<String>,
    },
    SetLimit(u32),
    /// An archived feature comes back.
    Reopen {
        feature: String,
    },
}

/// What an act left behind, for the screen to go on from.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Done {
    /// The creation that began, or the feature it made.
    pub(crate) creation: Option<String>,
    pub(crate) feature: Option<String>,
    /// The run that started.
    pub(crate) run: Option<String>,
    /// The rule alone picked the wave: there was nothing to weigh.
    pub(crate) by_rule: Option<bool>,
}

fn key() -> String {
    uuid::Uuid::new_v4().to_string()
}

type Failed = PersistenceServiceError;

fn refused(reason: String) -> Failed {
    Failed::Validation(reason)
}

/// Runs one act on the core. Never on the interface thread.
pub(crate) fn carry_out(core: &Arc<AppCore>, project: &str, act: &Act) -> Result<Done, Failed> {
    let service = core.persistence();
    let forge = FeatureForgeService::new(service.clone());
    let mut done = Done::default();
    match act {
        Act::Begin { text, note } => {
            let seed = match note {
                Some(note_id) => CreationSeed::Note {
                    note_id: note_id.clone(),
                    text: text.clone(),
                },
                None => CreationSeed::Text { text: text.clone() },
            };
            let made = service.start_feature_creation(project, seed)?;
            done.creation = Some(made.id);
            done.feature = Some(made.feature_id);
        }
        Act::Answer {
            checkpoint,
            position,
            text,
        } => {
            let outcome =
                service.answer_pipeline_question(checkpoint, *position, text.as_deref(), &key())?;
            if let CheckpointOutcome::Refused { reason } = outcome {
                return Err(refused(reason));
            }
        }
        Act::Cards {
            creation,
            version,
            cards,
            decision,
            note,
        } => {
            for card in cards {
                service.decide_creation_card(
                    creation,
                    CreationStep::Plan,
                    *version,
                    card,
                    *decision,
                    note.as_deref(),
                )?;
            }
        }
        Act::AnswerPlan {
            creation,
            version,
            note,
        } => service.answer_creation_plan(creation, *version, note.as_deref())?,
        Act::MoreRound { execution, agent } => {
            let outcome = service.resolve_loop_exhausted(
                execution,
                agent,
                LoopExhaustedAction::MoreRound,
                &key(),
                None,
            )?;
            if let LoopActionOutcome::Refused { reason } = outcome {
                return Err(refused(reason));
            }
        }
        Act::WithWarnings { creation } => {
            let outcome = service.proceed_creation_plan_with_warnings(creation, &key())?;
            if let LoopActionOutcome::Refused { reason } = outcome {
                return Err(refused(reason));
            }
        }
        Act::MoreBalance { creation } => service.extend_creation_budget(creation)?,
        Act::Resume { execution } => {
            service.resume_pipeline_execution(execution)?;
        }
        Act::Stop { creation } => service.stop_feature_creation(creation)?,
        Act::BeginAgain { feature, text } => {
            let made = service
                .start_feature_creation(project, CreationSeed::Text { text: text.clone() })?;
            forge.archive(project, feature, "Begun again from the same idea.")?;
            done.creation = Some(made.id);
            done.feature = Some(made.feature_id);
        }
        Act::FlagAssumption {
            creation,
            assumption,
            flagged,
        } => service.flag_creation_assumption(creation, assumption, *flagged)?,
        Act::FlagCheck {
            creation,
            version,
            item,
            flagged,
            answer,
        } => service.flag_creation_checklist_item(
            creation,
            *version,
            item,
            *flagged,
            answer.as_deref(),
        )?,
        Act::Grade {
            creation,
            version,
            grades,
        } => service.grade_creation_assessment(creation, *version, *grades)?,
        Act::Approve {
            creation,
            brief,
            plan,
        } => service.approve_feature_creation(creation, *brief, *plan)?,
        Act::Archive {
            creation,
            feature,
            reason,
        } => match creation {
            Some(creation) => service.archive_feature_creation(creation, reason)?,
            None => forge.archive(project, feature, reason)?,
        },
        Act::Dependency {
            creation,
            feature,
            direction,
            accept,
        } => service.decide_creation_dependency(creation, feature, *direction, *accept)?,
        Act::SuggestWave { creation } => {
            let (_, by_rule) = service.suggest_creation_wave(creation)?;
            done.by_rule = Some(by_rule);
        }
        Act::ChooseWave { creation, wave } => service.choose_creation_wave(creation, *wave)?,
        Act::Finish {
            creation,
            implement,
            ..
        } => {
            let action = if *implement {
                refresh_clis(core, project)?;
                ReadyAction::ImplementNow
            } else {
                ReadyAction::LeaveInWave
            };
            let made = service.finish_feature_creation(creation, action)?;
            done.run = forge
                .snapshot(project)?
                .tasks
                .iter()
                .filter(|task| task.draft.feature_id.as_deref() == Some(made.id.as_str()))
                .find_map(|task| task.active_pulsation_id.clone());
            done.feature = Some(made.id);
        }
        Act::Change {
            creation,
            step,
            note,
            settles,
        } => {
            service.change_feature_creation(creation, *step, note)?;
            if let Some(assumption) = settles {
                service.flag_creation_assumption(creation, assumption, false)?;
            }
        }
        Act::UsePlan { creation, choice } => {
            service.use_creation_plan(creation, choice)?;
        }
        Act::Analyse {
            creation,
            assessment,
            rule,
        } => service.request_rupture_analysis(creation, *assessment, rule)?,
        Act::NotAConflict {
            creation,
            assessment,
            rule,
            reason,
        } => service.mark_creation_non_conflict(creation, *assessment, rule, reason)?,
        Act::Break { creation, request } => service.approve_creation_rupture(creation, request)?,
        Act::LoadProject { creation, load } => {
            service.answer_creation_load_offer(creation, *load)?;
        }
        Act::Place {
            feature,
            wave,
            before,
        } => {
            forge.place(project, feature, *wave, before.as_deref())?;
        }
        Act::Evidence {
            feature,
            revision,
            criterion,
        } => {
            forge.request_evidence(project, feature, *revision, criterion)?;
        }
        Act::Complete {
            feature,
            revision,
            reason,
        } => match reason {
            Some((reason, missing)) => forge.complete_with_reason(
                project,
                feature,
                *revision,
                &CompletionReceipt {
                    reason: reason.clone(),
                    missing: missing.clone(),
                },
            )?,
            None => forge.complete_proven(project, feature, *revision)?,
        },
        Act::Correct {
            feature,
            revision,
            missing,
        } => {
            let made =
                service.start_corrective_revision(project, feature, *revision, missing.clone())?;
            done.creation = Some(made.id);
            done.feature = Some(made.feature_id);
        }
        Act::Implement {
            title,
            tasks,
            entering,
        } => {
            refresh_clis(core, project)?;
            let before = forge.snapshot(project)?;
            // Nothing started: each feature goes back to the wave and the place it had.
            let put_back = || {
                for feature in entering {
                    let features = &before.features;
                    let Some(at) = features.iter().position(|known| known.id == *feature) else {
                        continue;
                    };
                    let wave = features[at].wave;
                    let next = features[at + 1..]
                        .iter()
                        .find(|known| known.wave == wave && !entering.contains(&known.id));
                    let next = next.map(|known| known.id.as_str());
                    // The first trouble is the one to tell.
                    let _ = forge.place(project, feature, wave, next);
                }
            };
            for feature in entering {
                if let Err(error) = forge.place(project, feature, Some(Wave::Current), None) {
                    put_back();
                    return Err(error);
                }
            }
            let request = CreatePulsationFromTasksRequest {
                project_id: project.to_owned(),
                request_id: key(),
                title: title.clone(),
                tasks: tasks
                    .iter()
                    .map(|(task, revision)| TaskSelection {
                        task_id: task.clone(),
                        expected_revision: *revision,
                        manual_path_hint: None,
                    })
                    .collect(),
            };
            match TaskService::new(service.clone()).dispatch(request) {
                Ok(run) => done.run = Some(run.id),
                Err(error) => {
                    put_back();
                    return Err(error);
                }
            }
        }
        Act::SetLimit(limit) => forge.set_wave_limit(project, *limit)?,
        Act::Reopen { feature } => {
            forge.reopen(project, feature)?;
        }
    }
    Ok(done)
}

/// Which CLIs answer is asked again before anything starts, as every other way of starting does.
fn refresh_clis(core: &Arc<AppCore>, project: &str) -> Result<(), Failed> {
    core.runtime_handle()
        .block_on(core.terminals().refresh_stage_discovery(project))
        .map_err(|error| Failed::Cli {
            code: error.code().into(),
            message: error.to_string(),
        })
        .map(|_| ())
}

/// What is read of the project, off the interface thread.
pub(crate) fn read(core: &Arc<AppCore>, project: &str) -> Result<ForgeReading, Failed> {
    core.persistence().forge_reading(project)
}

impl AppModel {
    /// Does one act and reads the project again. One at a time: a second press while one runs is
    /// not a second act.
    pub(crate) fn do_in_forge(&mut self, act: Act, cx: &mut Context<Self>) {
        if self.forge_v4.busy.is_some() {
            return;
        }
        self.forge_v4.error = None;
        #[cfg(any(test, feature = "visual-qa"))]
        if self.forge_v4.demo {
            self.forge_v4.serial += 1;
            let here = self.still_here(&act);
            let outcome = super::demo::play(&mut self.forge_v4, &act);
            self.derive_forge_v4();
            self.after_act(act, outcome, here, cx);
            return;
        }
        let (Some(core), Some(project)) = (self.core.clone(), self.open_project_id(cx)) else {
            return;
        };
        self.forge_v4.busy = Some(act.clone());
        self.forge_v4.serial += 1;
        let serial = self.forge_v4.serial;
        let runtime = core.runtime_handle().clone();
        cx.spawn(async move |this, cx| {
            let of = project.clone();
            let run = act.clone();
            let finished = runtime
                .spawn_blocking(move || {
                    let outcome = carry_out(&core, &of, &run).map_err(|error| error.to_string());
                    (outcome, read(&core, &of).map_err(|error| error.to_string()))
                })
                .await;
            this.update(cx, |model, cx| {
                // Another project may have an act of its own on the way by now.
                if model.forge_v4.serial == serial {
                    model.forge_v4.busy = None;
                }
                if model.open_project_id(cx).as_deref() != Some(project.as_str()) {
                    if let Ok((Err(error), _)) = finished {
                        model.push_header_notice(HeaderNoticeKind::Warning, error, cx);
                    }
                    return;
                }
                match finished {
                    Ok((outcome, read)) => {
                        // Where the developer is, before what was read moves the screen.
                        let here = model.still_here(&act);
                        match read {
                            Ok(read) => model.take_forge_v4(&project, read),
                            Err(error) => model.forge_v4.error = Some(error),
                        }
                        model.after_act(act, outcome, here, cx);
                        // The next steps, the badges and the Companion read the same project.
                        model.refresh_forge_facts(cx);
                        model.refresh_needs_you(cx);
                    }
                    Err(error) => {
                        model.forge_v4.journey.sent = None;
                        model.forge_trouble(error.to_string(), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The developer is still where the act began: only then does the screen go on from it.
    fn still_here(&self, act: &Act) -> bool {
        let state = &self.forge_v4;
        let on_journey = |creation: Option<&str>| {
            state.place == Place::Journey && state.journey.creation.as_deref() == creation
        };
        let on = |feature: &str| match &state.place {
            Place::Feature(open) => open == feature,
            Place::Journey => state
                .current()
                .is_some_and(|read| read.view.feature_id == feature),
            _ => false,
        };
        self.active_view() == AppView::Forge
            && match act {
                Act::Begin { .. } => on_journey(None),
                Act::BeginAgain { feature, .. }
                | Act::Archive { feature, .. }
                | Act::Complete { feature, .. }
                | Act::Correct { feature, .. } => on(feature),
                Act::Cards { creation, .. }
                | Act::AnswerPlan { creation, .. }
                | Act::Approve { creation, .. }
                | Act::SuggestWave { creation }
                | Act::ChooseWave { creation, .. }
                | Act::Finish { creation, .. }
                | Act::Change { creation, .. }
                | Act::UsePlan { creation, .. }
                | Act::Break { creation, .. }
                | Act::NotAConflict { creation, .. }
                | Act::LoadProject { creation, .. } => on_journey(Some(creation)),
                _ => true,
            }
    }

    pub(crate) fn forge_trouble(&mut self, words: String, cx: &mut Context<Self>) {
        self.push_header_notice(HeaderNoticeKind::Warning, words.clone(), cx);
        self.forge_v4.error = Some(words);
    }
}
