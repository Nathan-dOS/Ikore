//! The offline demonstration of the Forge: the project of `Prototipo-v4-Forge.html`, so the app
//! and the approved prototype are compared with the same content (`4.6.7`), and the large one the
//! latency gate measures (63 features, 433 tasks). The acts of the screen play on this copy:
//! nothing runs and no model is called.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::Context;
use ikore_contracts::architecture::{
    ArchitectureRuleV1, DeclaredDependencyV1, FactCitationV1, FitUnitV1, GraphScope, RuleChecker,
};
use ikore_contracts::forge::{
    ApproveRuptureV1, ArchitectureBaseV1, ArchitectureContextV1, ArchitectureViewV1,
    AssessmentDependencyV1, AssessmentDimensionsV1, AssumptionCategoryV1, BriefAssumptionV1,
    DependencyDirectionV1, FeatureAssessmentV1, FeatureBriefV1, FeaturePlanV1, FitMarkV1, IceV1,
    PlanCriterionV1, PlanReviewV1, PlanReviewVerdictV1, PlanTaskKindV1, PlanTaskV1,
    QualityChecklistItemV1, RecommendationV1, RuptureAnalysisV1, RuptureComparisonV1,
    RuptureEntryV1, RuptureReachV1, TaskCriterionV1, TaskFitV1,
};
use ikore_core::feature_forge::{
    AcceptanceCriterion, Feature, FeatureBrief, FeatureDependency, FeatureEvaluation, FeatureState,
    ForgeSnapshot, TaskDraft, TaskEvidence, TaskKind, Wave, WorkTask,
};
use ikore_core::persistence_service::{
    CardDecision, CheckpointQuestion, CreationAgent, CreationCard, CreationModels,
    CreationQuestion, CreationReading, CreationSkySearch, CreationStep, CreationTurn, CreationView,
    DefaultAgentChoice, Delivery, ForgeReading, PlanChoice, QuestionChoice, ReachArrow,
    RuptureAnswer, RuptureChoices,
};

use super::acts::{Act, Done};
use super::{ForgeV4, Place};
use crate::app_model::AppModel;
use crate::pulsations_v4::history::{DAY, HOUR, MINUTE, Ms};
use crate::pulsations_v4::timeline::day_start;

pub(crate) const REPLAY: &str = "f-replay";
pub(crate) const ZOOM: &str = "f-zoom";
pub(crate) const NOTICES: &str = "creation-18";
pub(crate) const INSTANT: &str = "creation-17";

fn text(at: Ms) -> String {
    chrono::DateTime::from_timestamp_millis(at)
        .unwrap_or_default()
        .to_rfc3339()
}

/// A feature as the demonstration writes it.
struct Told {
    id: &'static str,
    title: &'static str,
    wave: Option<Wave>,
    state: FeatureState,
    /// Impact, confidence, effort.
    ice: (u8, u8, u8),
    level: u8,
    summary: &'static str,
    /// A criterion, and the run and the words of its proof.
    criteria: &'static [(&'static str, Option<(u64, &'static str)>)],
    waits: Option<&'static str>,
    tasks: &'static [&'static str],
    kind: TaskKind,
}

const PROJECT: [Told; 10] = [
    Told {
        id: REPLAY,
        title: "Replay of the Pulsations",
        wave: Some(Wave::Current),
        state: FeatureState::Executing,
        ice: (4, 4, 2),
        level: 2,
        summary: "See a pulse again at the pace it happened, with the cursor and the steps dimmed \
                  after it.",
        criteria: &[
            (
                "Playing the replay runs the pulse again at the pace it happened.",
                Some((42, "test replay_plays_in_order")),
            ),
            (
                "A thin cursor marks the moment, and the steps after it are dimmed.",
                None,
            ),
            (
                "The replay plays in 42 s, 20 s or 8 s.",
                Some((42, "test replay_speeds")),
            ),
            ("With 600 runs the replay loses no frames.", None),
        ],
        waits: None,
        tasks: &[
            "Blocks bar by pipeline",
            "Preview on hover",
            "Play slow, normal and fast",
            "Replay cursor on the lane",
            "Dimmed steps after the cursor",
            "Comets along the way",
            "Replay test with 600 runs",
        ],
        kind: TaskKind::Feature,
    },
    Told {
        id: ZOOM,
        title: "Canvas zoom",
        wave: Some(Wave::Current),
        state: FeatureState::ReadyForReview,
        ice: (5, 5, 3),
        level: 2,
        summary: "Bring the canvas closer around the cursor, with a flight of the camera to far \
                  nodes.",
        criteria: &[
            (
                "The wheel zooms around the cursor: the point under it stays in place.",
                Some((41, "test zoom_keeps_cursor_anchor")),
            ),
            (
                "The zoom stays between 10% and 400%.",
                Some((41, "test zoom_stops_at_the_limits")),
            ),
            (
                "The flight to a far node takes 900 ms at most.",
                Some((41, "frame gate, the flight of the camera")),
            ),
            ("The pinch on a trackpad is softer than the wheel.", None),
        ],
        waits: None,
        tasks: &[
            "Anchor of the cursor on the wheel",
            "Limits of the zoom",
            "Flight in three times",
            "Pinch with Ctrl and wheel",
            "Tests of the zoom",
            "Inertia of the zoom",
        ],
        kind: TaskKind::Feature,
    },
    Told {
        id: "f-quota",
        title: "Quota and retries",
        wave: Some(Wave::Current),
        state: FeatureState::Planned,
        ice: (5, 4, 3),
        level: 1,
        summary: "Without quota the run waits for it to come back and tries again, without \
                  spending tokens.",
        criteria: &[
            ("Without quota, the run waits and tries again.", None),
            ("It stops after three tries.", None),
            ("Waiting spends no tokens.", None),
        ],
        waits: Some("f-log"),
        tasks: &[
            "Read when the quota comes back",
            "Wait without spending tokens",
            "Try again up to three times",
            "Notice in the header",
            "Tests of the wait",
        ],
        kind: TaskKind::Feature,
    },
    Told {
        id: "f-log",
        title: "Log format",
        wave: Some(Wave::Next),
        state: FeatureState::Planned,
        ice: (4, 5, 3),
        level: 0,
        summary: "One event format for every CLI, with the time and the tokens.",
        criteria: &[
            ("Every CLI writes the same event format.", None),
            ("The format keeps the time and the tokens.", None),
            ("An old log can still be read.", None),
        ],
        waits: None,
        tasks: &[
            "Schema of the common event",
            "Adapter of Claude Code",
            "Adapter of Codex",
            "Migration of the old logs",
        ],
        kind: TaskKind::Foundation,
    },
    Told {
        id: "f-nebula",
        title: "Nebula",
        wave: Some(Wave::Next),
        state: FeatureState::Planned,
        ice: (5, 3, 2),
        level: 1,
        summary: "A repository of documentation alone, linked to the project and read at main.",
        criteria: &[
            (
                "The app reads the Nebula at main and never writes in it.",
                None,
            ),
            (
                "The Stars of the Nebula stay in the folder of the app.",
                None,
            ),
            ("Each profile has its own navigation.", None),
        ],
        waits: None,
        tasks: &[
            "Link the Nebula to the project",
            "Read at main",
            "Stars anchored in text",
            "Navigation profiles",
            "Search in the Nebula",
            "Tests of the reading",
        ],
        kind: TaskKind::Feature,
    },
    Told {
        id: "f-wiki",
        title: "Wiki of the Observatory",
        wave: Some(Wave::Horizon),
        state: FeatureState::Planned,
        ice: (3, 3, 2),
        level: 2,
        summary: "A GitHub Wiki made from the notes of the Observatory.",
        criteria: &[
            ("The Wiki comes from the notes, never edited by hand.", None),
            ("The sidebar follows the hub of the Observatory.", None),
        ],
        waits: Some("f-nebula"),
        tasks: &[
            "Generate the pages",
            "Build the sidebar",
            "Publish to the Wiki",
        ],
        kind: TaskKind::Feature,
    },
    Told {
        id: "f-themes",
        title: "Themes",
        wave: Some(Wave::Horizon),
        state: FeatureState::Planned,
        ice: (2, 5, 3),
        level: 3,
        summary: "Colour themes beyond light and dark.",
        criteria: &[(
            "A new theme does not change the colours of the states.",
            None,
        )],
        waits: None,
        tasks: &[
            "Palette by theme",
            "Choice in Settings",
            "Check the contrast",
        ],
        kind: TaskKind::Adjustment,
    },
    Told {
        id: "f-shortcuts",
        title: "Shortcuts of the canvas",
        wave: None,
        state: FeatureState::Approved,
        ice: (3, 4, 2),
        level: 2,
        summary: "Shortcuts to move on the canvas without the mouse.",
        criteria: &[
            ("The arrows move between the nodes.", None),
            ("The shortcuts are listed in Settings.", None),
        ],
        waits: Some(ZOOM),
        tasks: &[
            "Move between nodes with the arrows",
            "Zoom with the keyboard",
            "List in Settings",
            "Tests of the shortcuts",
        ],
        kind: TaskKind::Feature,
    },
    Told {
        id: "f-logs-v4",
        title: "Logs, the new screen",
        wave: Some(Wave::Current),
        state: FeatureState::Done,
        ice: (5, 3, 2),
        level: 2,
        summary: "The run of each agent, with the tape and the blocks.",
        criteria: &[
            (
                "The tape shows where the time went.",
                Some((40, "approved by you")),
            ),
            (
                "The blocks follow the tape.",
                Some((40, "test blocks_follow_tape")),
            ),
        ],
        waits: None,
        tasks: &[
            "Explorer and patterns",
            "Tape of tracks",
            "Blocks and minimap",
            "Recorded terminal",
        ],
        kind: TaskKind::Feature,
    },
    Told {
        id: "f-pulsations-v4",
        title: "Pulsations, the new screen",
        wave: Some(Wave::Current),
        state: FeatureState::Done,
        ice: (5, 5, 3),
        level: 2,
        summary: "The lanes of pulses, the map and the trail.",
        criteria: &[(
            "One lane per pipeline, in the order of the links.",
            Some((39, "approved by you")),
        )],
        waits: None,
        tasks: &["Lanes of pulses", "Map with the pulse", "Trail", "Grid"],
        kind: TaskKind::Feature,
    },
];

/// What was agreed about the features whose page is looked at: for whom, what is in, what is out
/// and a decision.
const AGREED: [(&str, &str, &str, &str, &str); 3] = [
    (
        REPLAY,
        "You, looking for the moment a run went wrong.",
        "The lanes, the map and the trail of a pulse.",
        "Exporting the replay as a video.",
        "The pace is of the whole pulse, never of one agent.",
    ),
    (
        ZOOM,
        "You, on a canvas with many pipelines.",
        "The wheel, the pinch and the flight to a node.",
        "A minimap that zooms by itself.",
        "The point under the cursor never leaves its place.",
    ),
    (
        "f-quota",
        "Whoever leaves runs going overnight.",
        "The wait, the three tries and the notice.",
        "Buying quota from inside the app.",
        "Waiting never starts another account by itself.",
    ),
];

const LOOSE: [(&str, TaskKind, &str); 4] = [
    (
        "The quota notice goes away too early",
        TaskKind::Bug,
        "ready",
    ),
    (
        "The canvas tooltip cuts the name of the agent",
        TaskKind::Adjustment,
        "ready",
    ),
    ("Update gpui", TaskKind::Foundation, "ready"),
    ("The log repeats the commit line", TaskKind::Bug, "done"),
];

fn task(id: String, title: String, kind: TaskKind, state: &str, feature: Option<&str>) -> WorkTask {
    WorkTask {
        project_id: crate::pipelines_v4::demo::PROJECT.into(),
        revision: 1,
        draft: TaskDraft {
            description: title.clone(),
            criteria: vec![AcceptanceCriterion {
                id: format!("{id}-c"),
                description: format!("{title} works, and a test proves it."),
            }],
            title,
            kind,
            dependencies: Vec::new(),
            feature_id: feature.map(str::to_owned),
        },
        id,
        feature_revision: feature.map(|_| 1),
        state: state.into(),
        active_pulsation_id: None,
        completed_pulsation_id: None,
    }
}

/// The runs of the `Pulsations` demonstration, so that a run opens there, by their number.
fn run_id(read: &ForgeReading, number: u64) -> Option<String> {
    let mut runs = read.runs.iter();
    runs.find(|run| run.pipeline_name == "Implementation" && run.number == number)
        .map(|run| run.id.clone())
}

struct Writing {
    read: ForgeReading,
    now: Ms,
}

impl Writing {
    fn feature(&mut self, told: &Told) {
        let place = self.read.snapshot.features.len();
        let done = told.state == FeatureState::Done || told.state == FeatureState::ReadyForReview;
        let mut brief = FeatureBrief {
            objective: told.summary.into(),
            behavior: told.summary.into(),
            foundation: told.level == 0,
            ..Default::default()
        };
        if let Some((_, audience, scope, out, decision)) =
            AGREED.iter().find(|(id, ..)| *id == told.id)
        {
            brief.audience = (*audience).into();
            brief.scope = (*scope).into();
            brief.exclusions = (*out).into();
            brief.decisions = vec![(*decision).into()];
        }
        for (index, (words, _)) in told.criteria.iter().enumerate() {
            brief.criteria.push(AcceptanceCriterion {
                id: format!("{}-{index}", told.id),
                description: (*words).into(),
            });
        }
        let first = run_id(&self.read, 42);
        let live = run_id(&self.read, 43);
        for (index, title) in told.tasks.iter().enumerate() {
            let id = format!("{}-t{index}", told.id);
            // The replay is on its way: three done, two running and two in line.
            let replay = told.id == REPLAY;
            let state = match index {
                _ if done => "done",
                0..=2 if replay => "done",
                _ if replay => "queued",
                _ => "ready",
            };
            let kind = match (told.kind, index) {
                (TaskKind::Foundation, 1..) => TaskKind::Feature,
                (kind, _) if title.starts_with("Inertia") => {
                    let _ = kind;
                    TaskKind::Adjustment
                }
                (kind, _) => kind,
            };
            let mut made = task(id.clone(), (*title).into(), kind, state, Some(told.id));
            if state == "done" {
                made.completed_pulsation_id = if replay {
                    first.clone()
                } else {
                    let of = told.criteria.iter().find_map(|(_, proof)| *proof);
                    of.and_then(|(number, _)| run_id(&self.read, number))
                };
            } else if replay {
                made.active_pulsation_id = live.clone();
            }
            if let Some(run) = made
                .completed_pulsation_id
                .clone()
                .or(made.active_pulsation_id.clone())
            {
                self.read.run_tasks.entry(run).or_default().push(id.clone());
            }
            // Each criterion is delivered by one task, and its proof is of that task.
            if let Some((_, proof)) = told.criteria.get(index) {
                let criterion = format!("{}-{index}", told.id);
                brief
                    .task_criterion_links
                    .insert(id.clone(), vec![criterion]);
                if state == "done"
                    && let Some((_, words)) = proof
                {
                    self.read.snapshot.integration_evidence.push(TaskEvidence {
                        task_id: id.clone(),
                        criterion_ids: vec![format!("{id}-c")],
                        artifact_positions: Vec::new(),
                        summary: (*words).into(),
                    });
                }
            }
            brief.task_bindings.insert(id.clone(), id);
            self.read.snapshot.tasks.push(made);
        }
        let (impact, confidence, effort) = told.ice;
        self.read.snapshot.features.push(Feature {
            id: told.id.into(),
            project_id: crate::pipelines_v4::demo::PROJECT.into(),
            title: told.title.into(),
            original_idea: told.summary.into(),
            revision: 1,
            approved_revision: Some(1),
            state: told.state,
            brief,
            evaluation: FeatureEvaluation {
                impact: Some(impact),
                confidence: Some(confidence),
                effort: Some(effort),
                ..Default::default()
            },
            structural_level: told.level,
            wave: told.wave,
            position: place as i64,
            archive_reason: None,
        });
        if let Some(waits) = told.waits {
            self.read.snapshot.dependencies.push(link(told.id, waits));
        }
        if told.state == FeatureState::Done {
            // Yesterday at 18:40, and the day before at 16:10.
            let today = day_start(self.now);
            let at = if told.id == "f-logs-v4" {
                today - DAY + 18 * HOUR + 40 * MINUTE
            } else {
                today - 2 * DAY + 16 * HOUR + 10 * MINUTE
            };
            self.read.delivered.insert(
                told.id.into(),
                Delivery {
                    at: text(at),
                    reason: None,
                },
            );
        }
    }

    /// A feature that is being created: it has no tasks and no wave yet.
    fn created(&mut self, creation: CreationReading, title: &str) {
        let place = self.read.snapshot.features.len();
        self.read.snapshot.features.push(Feature {
            id: creation.view.feature_id.clone(),
            project_id: crate::pipelines_v4::demo::PROJECT.into(),
            title: title.into(),
            original_idea: creation.seed.clone(),
            revision: 1,
            approved_revision: None,
            state: FeatureState::Incubating,
            brief: FeatureBrief::default(),
            evaluation: FeatureEvaluation::default(),
            structural_level: 2,
            wave: None,
            position: place as i64,
            archive_reason: None,
        });
        self.read.creations.push(creation);
    }

    /// The project of the latency gate: 63 features and 433 tasks in all.
    fn volume(&mut self) {
        const NAMES: [&str; 16] = [
            "Export", "Import", "Filter", "Panel", "Notice", "Test", "Search", "Shortcut", "Theme",
            "Cache", "Agent", "Pipeline", "Commit", "Review", "Sky", "Note",
        ];
        const TAILS: [&str; 10] = [
            "of the runs",
            "of the canvas",
            "of the Logs",
            "by branch",
            "in the Companion",
            "of the Observatory",
            "of the quota",
            "of the history",
            "in batches",
            "on the Home",
        ];
        let kinds = [
            TaskKind::Feature,
            TaskKind::Adjustment,
            TaskKind::Bug,
            TaskKind::Foundation,
        ];
        let features = 63 - self.read.snapshot.features.len();
        let loose = 36;
        let left = 433 - self.read.snapshot.tasks.len() - loose;
        for index in 0..features {
            let id = format!("f-{index:02}");
            let title = format!("{} {}", NAMES[index * 7 % 16], TAILS[index * 3 % 10]);
            let wave = [
                Some(Wave::Next),
                Some(Wave::Horizon),
                Some(Wave::Horizon),
                None,
                Some(Wave::Current),
            ][index % 5];
            let done = index % 5 == 4;
            let brief = FeatureBrief {
                objective: "A feature of the large project.".into(),
                criteria: vec![AcceptanceCriterion {
                    id: format!("{id}-0"),
                    description: "It works on a project of this size.".into(),
                }],
                ..Default::default()
            };
            // Sizes that vary, and add up to what is left.
            let even = left / features + usize::from(index < left % features);
            let paired = features - features % 3;
            let number = if index < paired {
                [even - 3, even, even + 3][index % 3]
            } else {
                even
            };
            for part in 0..number {
                let made = task(
                    format!("{id}-t{part}"),
                    format!("{title}, part {}", part + 1),
                    kinds[(index + part) % 4],
                    if done { "done" } else { "ready" },
                    Some(&id),
                );
                self.read.snapshot.tasks.push(made);
            }
            if index % 3 == 1 && index > 3 && !done {
                let first = format!("f-{:02}", index - 3);
                if (index - 3) % 5 != 4 {
                    self.read.snapshot.dependencies.push(link(&id, &first));
                }
            }
            if done {
                let at = self.now - DAY - (index as i64 % 6) * 20 * HOUR;
                self.read.delivered.insert(
                    id.clone(),
                    Delivery {
                        at: text(at),
                        reason: None,
                    },
                );
            }
            self.read.snapshot.features.push(Feature {
                title,
                original_idea: String::new(),
                project_id: crate::pipelines_v4::demo::PROJECT.into(),
                revision: 1,
                approved_revision: Some(1),
                state: if done {
                    FeatureState::Done
                } else if wave.is_some() {
                    FeatureState::Planned
                } else {
                    FeatureState::Approved
                },
                brief,
                evaluation: FeatureEvaluation {
                    impact: Some(2 + (index % 4) as u8),
                    confidence: Some(2 + (index % 3) as u8),
                    effort: Some(1 + (index % 3) as u8),
                    ..Default::default()
                },
                structural_level: (index % 4) as u8,
                wave,
                position: (100 + index) as i64,
                archive_reason: None,
                id,
            });
        }
        for index in 0..loose {
            let made = task(
                format!("loose-{index}"),
                format!("Loose task {}", index + 1),
                kinds[1 + index % 3],
                if index % 3 == 2 { "done" } else { "ready" },
                None,
            );
            self.read.snapshot.tasks.push(made);
        }
    }
}

fn link(feature: &str, prerequisite: &str) -> FeatureDependency {
    FeatureDependency {
        feature_id: feature.into(),
        prerequisite_id: prerequisite.into(),
        rationale: String::new(),
        origin: Default::default(),
    }
}

/// What the demonstration shows of the project.
pub(crate) fn reading(now: Ms, large: bool) -> ForgeReading {
    let runs = crate::pulsations_v4::demo::history(now, false).runs;
    let mut writing = Writing {
        read: ForgeReading {
            snapshot: ForgeSnapshot {
                current_wave_limit: 3,
                composition_enabled: true,
                ..Default::default()
            },
            can_create: true,
            runs: runs
                .into_iter()
                .filter(|run| run.pipeline_name == "Implementation" && run.number >= 39)
                .collect(),
            ..Default::default()
        },
        now,
    };
    for told in &PROJECT {
        writing.feature(told);
    }
    let today = day_start(now);
    let instant = instant(text((today + 8 * HOUR + 55 * MINUTE).min(now)));
    writing.created(instant, "Instant Pulsations");
    let notices = notices(text((today + 9 * HOUR + 40 * MINUTE).min(now)));
    writing.created(notices, "Notices when it needs me");
    for (index, (title, kind, state)) in LOOSE.into_iter().enumerate() {
        let made = task(format!("loose:{index}"), title.into(), kind, state, None);
        writing.read.snapshot.tasks.push(made);
    }
    if large {
        writing.volume();
    }
    writing.read
}

// ------------------------------------------------------------------ the creations

fn plan_task(
    number: usize,
    title: &str,
    kind: PlanTaskKindV1,
    module: &str,
    links: &[&str],
) -> PlanTaskV1 {
    let id = format!("task-{number}");
    PlanTaskV1 {
        touched_modules: vec![unit(module)],
        new_dependencies: Vec::new(),
        story_ids: Vec::new(),
        title: title.into(),
        kind,
        description: title.into(),
        criteria: vec![TaskCriterionV1 {
            id: format!("{id}-1"),
            description: format!("{title}, with a test."),
        }],
        criterion_links: links.iter().map(|link| (*link).to_owned()).collect(),
        destination_hint: None,
        depends_on: Vec::new(),
        id,
    }
}

fn unit(name: &str) -> FitUnitV1 {
    FitUnitV1 {
        scope: GraphScope::Parts,
        name: name.into(),
    }
}

fn criterion(number: usize, outcome: &str, why: &str) -> PlanCriterionV1 {
    PlanCriterionV1 {
        story_ids: Vec::new(),
        id: format!("criterion-{number}"),
        outcome: outcome.into(),
        why: why.into(),
        verify: "A test, or a measure of the gate.".into(),
    }
}

fn fit(id: &str, mark: FitMarkV1, module: &str) -> TaskFitV1 {
    TaskFitV1 {
        task_id: id.into(),
        mark,
        modules: vec![unit(module)],
        dependencies: Vec::new(),
        touched_rules: Vec::new(),
        broken_rules: Vec::new(),
        to_check: Vec::new(),
        gaps: Vec::new(),
        comparison: String::new(),
    }
}

fn rules() -> Vec<ArchitectureRuleV1> {
    let rule = |id: &str, statement: &str, checker, expression| ArchitectureRuleV1 {
        schema_version: 1,
        id: id.into(),
        statement: statement.into(),
        checker,
        expression,
        exceptions: Vec::new(),
        constellation: "decisions/architecture".into(),
    };
    let mut rules = vec![
        rule(
            "R-07",
            "The interface does not open the database: only `ikore-core` uses `rusqlite`.",
            RuleChecker::App,
            FactCitationV1::DependencyOnlyIn {
                dependency: "rusqlite".into(),
                parts: vec!["ikore-core".into()],
            },
        ),
        rule(
            "R-12",
            "The history is read in pages, never all at once.",
            RuleChecker::Agent,
            FactCitationV1::NoDependency {
                scope: GraphScope::Regions,
                from: "pulsations".into(),
                to: "history".into(),
            },
        ),
    ];
    for number in 1..=12 {
        rules.push(rule(
            &format!("R-{:02}", if number < 7 { number } else { number + 20 }),
            "The parts depend on one another in one direction.",
            RuleChecker::App,
            FactCitationV1::NoCycle {
                scope: GraphScope::Parts,
            },
        ));
    }
    rules
}

fn architecture(started: &str, fits: Vec<TaskFitV1>) -> ArchitectureViewV1 {
    ArchitectureViewV1 {
        context: ArchitectureContextV1 {
            schema_version: 1,
            base: ArchitectureBaseV1::A,
            portrait_revision: Some(started.to_owned()),
            summary: String::new(),
            parts: vec!["ikore-core".into(), "ikore-ui".into(), "ikore-app".into()],
            selected_units: Vec::new(),
            rules: rules(),
            stars: Vec::new(),
            gaps: Vec::new(),
            light_only: false,
        },
        base_line: String::new(),
        fit_line: String::new(),
        fits,
        warning: None,
        offer_load: false,
        load_requested: None,
        ruptures: Vec::new(),
        stronger_model: None,
        suggested_expiry: String::new(),
    }
}

fn agent(
    id: &str,
    name: &str,
    model: &str,
    status: &str,
    turns: u32,
    tokens: i64,
) -> CreationAgent {
    CreationAgent {
        id: id.into(),
        name: name.into(),
        backend: "Claude".into(),
        model: model.into(),
        status: status.into(),
        runs: turns,
        started_at: None,
        finished_at: None,
        error: None,
        tokens,
        searches: Vec::new(),
    }
}

fn agents(at: CreationStep) -> Vec<CreationAgent> {
    let past = |step: CreationStep| {
        super::steps::step_index(at) > super::steps::step_index(step)
            || at == step && step != CreationStep::Conversation
    };
    let of = |done: bool| if done { "completed" } else { "waiting" };
    let planned = past(CreationStep::Plan);
    let assessed = past(CreationStep::Assessment);
    let mut amber = agent(
        "amber",
        "Amber",
        "opus 5.5",
        if planned { "completed" } else { "waiting" },
        if planned { 3 } else { 1 },
        if planned { 21_400 } else { 4_100 },
    );
    amber.searches = vec![
        CreationSkySearch {
            kind: "features".into(),
            found: 3,
        },
        CreationSkySearch {
            kind: "glossary".into(),
            found: 2,
        },
    ];
    let mut compass = agent(
        "compass",
        "Compass",
        "opus 5.5",
        of(planned),
        u32::from(planned),
        if planned { 31_200 } else { 0 },
    );
    if planned {
        compass.searches = vec![CreationSkySearch {
            kind: "components".into(),
            found: 4,
        }];
    }
    vec![
        amber,
        compass,
        agent(
            "prumo",
            "Prumo",
            "sonnet 5.5",
            of(planned),
            u32::from(planned),
            if planned { 12_800 } else { 0 },
        ),
        agent(
            "sextant",
            "Sextant",
            "opus 5.5",
            of(assessed),
            u32::from(assessed),
            if assessed { 16_300 } else { 0 },
        ),
    ]
}

fn blank(id: &str, feature: &str, number: u64, seed: &str, started: String) -> CreationReading {
    let choice = |model: &str| DefaultAgentChoice {
        backend: "claude".into(),
        model: model.into(),
    };
    let agents = agents(CreationStep::Conversation);
    CreationReading {
        view: CreationView {
            architecture: None,
            id: id.into(),
            feature_id: feature.into(),
            execution_id: format!("pulse-create-feature-{number}"),
            seed_note_id: None,
            step: CreationStep::Conversation,
            pause_reason: None,
            models: CreationModels {
                amber: choice("opus 5.5"),
                compass: choice("opus 5.5"),
                prumo: choice("sonnet 5.5"),
                sextant: choice("opus 5.5"),
            },
            budget_tokens: 300_000,
            spent_tokens: agents.iter().map(|agent| agent.tokens).sum(),
            brief: None,
            plan: None,
            plan_versions: Vec::new(),
            plan_findings: Vec::new(),
            plan_review: None,
            plan_card_why: BTreeMap::new(),
            checklist_flags: BTreeMap::new(),
            assessment: None,
            notices: Vec::new(),
            approved_versions: None,
            wave: None,
            wave_suggested: None,
            suggested_batches: Vec::new(),
        },
        number,
        status: "running".into(),
        seed: seed.into(),
        correction: None,
        started_at: started,
        branch: "main".into(),
        greenfield: false,
        principles: vec!["PROJECT_AGENT.md".into()],
        talk: Vec::new(),
        question: None,
        pause: None,
        waits_for_review: false,
        plan_cards: BTreeMap::new(),
        dependency_cards: BTreeMap::new(),
        flagged_assumptions: BTreeSet::new(),
        agents,
        ruptures: BTreeMap::new(),
        choices: BTreeMap::new(),
        assessed_ice: None,
        budget_ms: 45 * MINUTE,
        spent_ms: MINUTE,
    }
}

fn said(prompt: &str, answer: &str) -> CreationTurn {
    CreationTurn {
        prompt: prompt.into(),
        answer: Some(answer.into()),
        skipped: false,
    }
}

fn review() -> PlanReviewV1 {
    let item = |id: &str, question: &str, note: &str, status| QualityChecklistItemV1 {
        id: id.into(),
        question: question.into(),
        target_ref: "criterion-1".into(),
        status,
        fixed_question: None,
        note: note.into(),
    };
    PlanReviewV1 {
        summary: "The plan delivers what was asked.".into(),
        findings: Vec::new(),
        checklist: vec![
            item(
                "check-1",
                "Where does the product use each criterion?",
                "In the app itself, on the screen of each run.",
                PlanReviewVerdictV1::Ok,
            ),
            item(
                "check-2",
                "What happens when it is reopened, breaks in the middle or is deleted?",
                "It reads the state again when it opens.",
                PlanReviewVerdictV1::Ok,
            ),
            item(
                "check-3",
                "Who still uses what is removed?",
                "Nothing is removed.",
                PlanReviewVerdictV1::Ok,
            ),
        ],
    }
}

/// Every card of a plan, accepted.
fn accepted(plan: &FeaturePlanV1) -> BTreeMap<String, CreationCard> {
    let criteria = plan.criteria.iter().map(|each| &each.id);
    criteria
        .chain(plan.tasks.iter().map(|each| &each.id))
        .map(|id| {
            (
                id.clone(),
                CreationCard {
                    decision: CardDecision::Accept,
                    note: None,
                },
            )
        })
        .collect()
}

fn assumption(number: usize, words: &str, reason: &str) -> BriefAssumptionV1 {
    BriefAssumptionV1 {
        id: format!("assumption-{number}"),
        text: words.into(),
        reason: reason.into(),
        category: AssumptionCategoryV1::Scope,
    }
}

fn spent(read: &mut CreationReading) {
    read.agents = agents(read.view.step);
    read.view.spent_tokens = read.agents.iter().map(|agent| agent.tokens).sum();
    read.spent_ms = 2 * MINUTE + read.view.spent_tokens / 12;
}

fn notices(started: String) -> CreationReading {
    let mut read = blank(
        NOTICES,
        "f-notices",
        18,
        "I want a notice when a run stops and waits for me",
        started.clone(),
    );
    read.talk = vec![
        said(
            "One notice per question or checkpoint. Only on Windows for now?",
            "Yes, the phone later",
        ),
        said(
            "Should it also come while you are looking at Ikore?",
            "No, only when I am away",
        ),
    ];
    read.view.brief = Some((
        1,
        FeatureBriefV1 {
            title: "Notices when it needs me".into(),
            objective: "Tell you when a run stops and waits for you.".into(),
            audience: "You, away from the screen of Ikore.".into(),
            behavior: "A Windows notification for each question or checkpoint, with the summary \
                       and a button to open it."
                .into(),
            scope: "Windows notification; optional sound.".into(),
            exclusions: "The phone, for later.".into(),
            decisions: vec!["No notice while Ikore is in front.".into()],
            assumptions: vec![assumption(
                1,
                "One notice per run, not per agent.",
                "Three agents of the same run asking at once would be three notices.",
            )],
            ..Default::default()
        },
    ));
    let plan = FeaturePlanV1 {
        criteria: vec![
            criterion(
                1,
                "When a run stops on a question, a Windows notification arrives.",
                "It is what you asked, said in a way that can be tested.",
            ),
            criterion(
                2,
                "Clicking the notification opens the app on the question.",
                "The summary asks for a way to answer.",
            ),
            criterion(
                3,
                "With the app in front, no notification arrives.",
                "You answered that it is only for when you are away.",
            ),
        ],
        tasks: vec![
            plan_task(
                1,
                "Windows notification",
                PlanTaskKindV1::Feature,
                "ikore-app",
                &["criterion-1"],
            ),
            plan_task(
                2,
                "Open the app on the question",
                PlanTaskKindV1::Feature,
                "ikore-ui",
                &["criterion-2"],
            ),
            plan_task(
                3,
                "No notice with the app in front",
                PlanTaskKindV1::Adjustment,
                "ikore-ui",
                &["criterion-3"],
            ),
            plan_task(
                4,
                "Optional sound in Settings",
                PlanTaskKindV1::Adjustment,
                "ikore-ui",
                &["criterion-1"],
            ),
        ],
        foundation: false,
    };
    let mut extends = fit("task-1", FitMarkV1::Extends, "ikore-app");
    extends.comparison =
        "A new dependency in ikore-app, the Windows notification: the rules allow \
                          it, because ikore-core stays without the interface."
            .into();
    read.view.architecture = Some(architecture(
        &started,
        vec![
            extends,
            fit("task-2", FitMarkV1::Fits, "ikore-ui"),
            fit("task-3", FitMarkV1::Fits, "ikore-ui"),
            fit("task-4", FitMarkV1::Fits, "ikore-ui"),
        ],
    ));
    read.plan_cards = accepted(&plan);
    read.view.plan = Some((1, plan));
    read.view.plan_versions = vec![1];
    read.view.plan_review = Some((1, review()));
    read.view.assessment = Some((
        1,
        FeatureAssessmentV1 {
            architecture_check: None,
            ice: IceV1 {
                impact: 4,
                impact_why: "You miss questions when you leave the computer.".into(),
                confidence: 4,
                confidence_why: "Windows already has the notification, and the app knows when it \
                                 is needed."
                    .into(),
                effort: 2,
                effort_why: "Four small tasks in two parts of the app.".into(),
            },
            dimensions: AssessmentDimensionsV1 {
                value: "Runs stay stopped waiting for you.".into(),
                alignment: "It follows “needs you”, in the header.".into(),
                feasibility: "Windows already has the native notification.".into(),
                usability: "It works without setting anything up.".into(),
            },
            level: 2,
            recommendation: RecommendationV1::Approve,
            rationale: "You miss questions when you leave the computer.".into(),
            conflicts: Vec::new(),
            dependencies: vec![AssessmentDependencyV1 {
                feature_id: "f-quota".into(),
                direction: DependencyDirectionV1::Waits,
                confidence: 3,
                rationale: "The quota notice would use the same channel.".into(),
            }],
        },
    ));
    read.view.step = CreationStep::Assessment;
    read.waits_for_review = true;
    spent(&mut read);
    read
}

fn instant(started: String) -> CreationReading {
    let mut read = blank(
        INSTANT,
        "f-instant",
        17,
        "The Pulsations take long to open with much history. I need it to open at once: it is \
         essential",
        started.clone(),
    );
    read.talk = vec![
        said(
            "Open at once, even with 10 thousand runs. What is the goal?",
            "Less than 100 ms, even if the architecture has to change",
        ),
        said(
            "What may still arrive after the lanes are on the screen?",
            "The older history, while I look",
        ),
    ];
    read.view.brief = Some((
        1,
        FeatureBriefV1 {
            title: "Instant Pulsations".into(),
            objective: "Open the Pulsations at once, even with 10 thousand runs.".into(),
            audience: "You, opening the Pulsations of a project with much history.".into(),
            behavior: "The lanes appear in less than 100 ms, and the rest of the history arrives \
                       while you look."
                .into(),
            scope: "Opening the Pulsations; reading the history.".into(),
            exclusions: "The Logs and the Observatory.".into(),
            decisions: vec![
                "The goal is 100 ms with 10 thousand runs.".into(),
                "You accept breaking a rule of the architecture, if it is needed.".into(),
            ],
            assumptions: vec![assumption(
                1,
                "A run that is going on shows at once, as today.",
                "What is live cannot get worse.",
            )],
            ..Default::default()
        },
    ));
    let mut direct = plan_task(
        3,
        "Read the history straight from the database in the Pulsations",
        PlanTaskKindV1::Feature,
        "ikore-ui",
        &["criterion-1"],
    );
    direct.new_dependencies = vec![DeclaredDependencyV1 {
        scope: GraphScope::Parts,
        from: "ikore-ui".into(),
        to: "rusqlite".into(),
    }];
    let plan = FeaturePlanV1 {
        criteria: vec![
            criterion(
                1,
                "With 10 thousand runs, the Pulsations show the lanes in less than 100 ms.",
                "It is your goal, said in a way that can be measured.",
            ),
            criterion(
                2,
                "The rest of the history arrives without holding the screen.",
                "The lanes come first.",
            ),
            criterion(
                3,
                "A run that is going on shows at once, as today.",
                "What is live cannot get worse.",
            ),
        ],
        tasks: vec![
            plan_task(
                1,
                "Measure the opening with 10 thousand runs",
                PlanTaskKindV1::Feature,
                "ikore-ui",
                &["criterion-1"],
            ),
            plan_task(
                2,
                "Lanes first, the rest later",
                PlanTaskKindV1::Feature,
                "ikore-ui",
                &["criterion-2"],
            ),
            direct.clone(),
            plan_task(
                4,
                "Read in pages of 200",
                PlanTaskKindV1::Feature,
                "ikore-core",
                &["criterion-2"],
            ),
            plan_task(
                5,
                "Cache of the lanes in memory",
                PlanTaskKindV1::Adjustment,
                "ikore-ui",
                &["criterion-3"],
            ),
        ],
        foundation: false,
    };
    let mut breaks = fit("task-3", FitMarkV1::Breaks, "ikore-ui");
    breaks.dependencies = direct.new_dependencies.clone();
    breaks.touched_rules = vec!["R-07".into(), "R-12".into()];
    breaks.broken_rules = vec!["R-07".into()];
    breaks.to_check = vec!["R-12".into()];
    breaks.comparison = "It adds ikore-ui → rusqlite, and R-07 says that only ikore-core uses \
                         rusqlite."
        .into();
    let mut extends = fit("task-5", FitMarkV1::Extends, "ikore-ui");
    extends.comparison = "A new cache module in the Pulsations, as the cache of the canvas.".into();
    let mut view = architecture(
        &started,
        vec![
            fit("task-1", FitMarkV1::Fits, "ikore-ui"),
            fit("task-2", FitMarkV1::Fits, "ikore-ui"),
            breaks,
            fit("task-4", FitMarkV1::Fits, "ikore-core"),
            extends,
        ],
    );
    let conflict = |rule: &str, evidence: &str, files: &[&str], agent: bool| RuptureAnalysisV1 {
        rule_id: rule.into(),
        entry: RuptureEntryV1::Assessment,
        evidence: evidence.into(),
        reach: RuptureReachV1 {
            modules: vec![
                "ikore-ui".into(),
                "ikore-core".into(),
                "rusqlite".into(),
                "ikore-contracts".into(),
            ],
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            features: vec!["f-quota".into(), "f-log".into()],
            gaps: Vec::new(),
        },
        plan_version: 1,
        state: "open".into(),
        alternative_version: None,
        alternative_reach: None,
        alternative: None,
        agent_checked: agent,
        comparison: None,
    };
    view.ruptures = vec![
        conflict(
            "R-07",
            "“Read the history straight from the database in the Pulsations” would add ikore-ui → \
             rusqlite. Today 0 of 214 uses of rusqlite are outside ikore-core.",
            &[
                "crates/ikore-ui/src/pulsations_v4/history.rs",
                "crates/ikore-ui/src/pulsations_v4/lanes.rs",
                "crates/ikore-ui/Cargo.toml",
            ],
            false,
        ),
        conflict(
            "R-12",
            "The same task may bring the 10 thousand runs at once: Sextant read it and is not \
             sure.",
            &["crates/ikore-ui/src/pulsations_v4/history.rs"],
            true,
        ),
    ];
    read.view.architecture = Some(view);
    read.plan_cards = accepted(&plan);
    read.view.plan = Some((1, plan));
    read.view.plan_versions = vec![1];
    read.view.plan_review = Some((1, review()));
    read.view.assessment = Some((
        1,
        FeatureAssessmentV1 {
            architecture_check: None,
            ice: IceV1 {
                impact: 5,
                impact_why: "You open the Pulsations many times a day.".into(),
                confidence: 3,
                confidence_why: "The risk is in breaking R-07.".into(),
                effort: 3,
                effort_why: "Five tasks, two of them in the reading of the history.".into(),
            },
            dimensions: AssessmentDimensionsV1 {
                value: "The Pulsations take 1.4 s to open on a large project.".into(),
                alignment: "The Pulsations are the record of the runs.".into(),
                feasibility: "The goal of 100 ms only comes with reading the database straight, \
                              which breaks R-07."
                    .into(),
                usability: "Nothing changes for you, only the wait.".into(),
            },
            level: 2,
            recommendation: RecommendationV1::Approve,
            rationale: "You open the Pulsations many times a day; the risk is in breaking R-07."
                .into(),
            conflicts: Vec::new(),
            dependencies: vec![AssessmentDependencyV1 {
                feature_id: "f-log".into(),
                direction: DependencyDirectionV1::Waits,
                confidence: 2,
                rationale: "A summary of the history, if it comes one day, would use the common \
                            event format."
                    .into(),
            }],
        },
    ));
    let choices = |arrows: Vec<ReachArrow>, replacement| RuptureChoices {
        paths: vec!["crates/ikore-ui/src/pulsations_v4/history.rs".into()],
        replacement,
        arrows,
        cases: Some((214, 0)),
    };
    let arrow = |from: &str, to: &str, new: bool| ReachArrow {
        from: from.into(),
        to: to.into(),
        new,
    };
    let mut rewritten = rules().remove(0);
    rewritten.statement =
        "Only `ikore-core` and `ikore-ui` use `rusqlite`: the interface only reads.".into();
    rewritten.expression = FactCitationV1::DependencyOnlyIn {
        dependency: "rusqlite".into(),
        parts: vec!["ikore-core".into(), "ikore-ui".into()],
    };
    read.choices.insert(
        "R-07".into(),
        choices(
            vec![
                arrow("ikore-ui", "ikore-core", false),
                arrow("ikore-core", "rusqlite", false),
                arrow("ikore-ui", "ikore-contracts", false),
                arrow("ikore-ui", "rusqlite", true),
            ],
            Some(rewritten),
        ),
    );
    let mut for_agent = choices(vec![arrow("ikore-ui", "ikore-core", false)], None);
    for_agent.cases = None;
    read.choices.insert("R-12".into(), for_agent);
    read.view.step = CreationStep::Assessment;
    read.waits_for_review = true;
    spent(&mut read);
    read
}

/// The three questions of a creation that begins in the demonstration.
const QUESTIONS: [(&str, &[&str]); 3] = [
    (
        "Who is going to use the file?",
        &["Me, in a spreadsheet", "Another tool, by script", "Both"],
    ),
    (
        "What becomes a line of the file?",
        &["A run", "A run of an agent", "Both, in separate files"],
    ),
    (
        "Do the filters of the screen apply to the file?",
        &["Yes, what is on the screen", "No, everything"],
    ),
];

fn ask(read: &mut CreationReading) {
    let asked = read.talk.len();
    let Some((prompt, options)) = QUESTIONS.get(asked) else {
        return;
    };
    read.talk.push(CreationTurn {
        prompt: (*prompt).into(),
        answer: None,
        skipped: false,
    });
    read.question = Some(CreationQuestion {
        checkpoint_id: format!("ask-{asked}"),
        question: CheckpointQuestion {
            prompt: (*prompt).into(),
            options: options
                .iter()
                .enumerate()
                .map(|(index, label)| QuestionChoice {
                    label: (*label).into(),
                    recommended: index == 0,
                })
                .collect(),
        },
        position: 0,
        total: 1,
    });
}

/// The conversation ended: Amber wrote the brief and Compass the plan.
fn planned(read: &mut CreationReading) {
    read.question = None;
    read.view.brief = Some((
        1,
        FeatureBriefV1 {
            title: "Export the history as CSV".into(),
            objective: "Export the history of the runs to a CSV file.".into(),
            audience: read.talk[0].answer.clone().unwrap_or_default(),
            behavior: "One line per run: pipeline, branch, start, duration, state and cost.".into(),
            scope: "What the filters of the Pulsations show.".into(),
            exclusions: "PDF and charts.".into(),
            assumptions: vec![assumption(
                1,
                "The separator is a comma, and the file is UTF-8.",
                "Every spreadsheet opens it.",
            )],
            ..Default::default()
        },
    ));
    let plan = FeaturePlanV1 {
        criteria: vec![
            criterion(
                1,
                "Clicking “Export” makes a CSV with one line per run.",
                "It is what you asked, said in a way that can be tested.",
            ),
            criterion(
                2,
                "The file respects the filters of the screen.",
                "You answered that what is on the screen goes.",
            ),
            criterion(
                3,
                "A history of 10 thousand runs exports in less than 3 s.",
                "A large project gets close to it.",
            ),
        ],
        tasks: vec![
            plan_task(
                1,
                "“Export” button in the Pulsations",
                PlanTaskKindV1::Feature,
                "ikore-ui",
                &["criterion-1"],
            ),
            plan_task(
                2,
                "Write the CSV from the history",
                PlanTaskKindV1::Feature,
                "ikore-core",
                &["criterion-1"],
            ),
            plan_task(
                3,
                "Apply the filters of the screen",
                PlanTaskKindV1::Feature,
                "ikore-ui",
                &["criterion-2"],
            ),
            plan_task(
                4,
                "Test with 10 thousand runs",
                PlanTaskKindV1::Feature,
                "ikore-core",
                &["criterion-3"],
            ),
        ],
        foundation: false,
    };
    let mut extends = fit("task-2", FitMarkV1::Extends, "ikore-core");
    extends.comparison = "A new module in ikore-core, as the logs have: the rules allow it.".into();
    read.view.architecture = Some(architecture(
        &read.started_at.clone(),
        vec![
            fit("task-1", FitMarkV1::Fits, "ikore-ui"),
            extends,
            fit("task-3", FitMarkV1::Fits, "ikore-ui"),
            fit("task-4", FitMarkV1::Fits, "ikore-core"),
        ],
    ));
    read.view.plan = Some((1, plan));
    read.view.plan_versions = vec![1];
    read.view.plan_review = Some((1, review()));
    read.view.step = CreationStep::Plan;
    read.waits_for_review = true;
    spent(read);
}

fn assessed(read: &mut CreationReading) {
    read.view.assessment.get_or_insert_with(|| {
        (
            1,
            FeatureAssessmentV1 {
                architecture_check: None,
                ice: IceV1 {
                    impact: 4,
                    impact_why: "You asked for it twice this month.".into(),
                    confidence: 3,
                    confidence_why: "The risk is in the size of the file.".into(),
                    effort: 2,
                    effort_why: "The data is already there.".into(),
                },
                dimensions: AssessmentDimensionsV1 {
                    value: "You asked for it twice this month.".into(),
                    alignment: "It fits the Pulsations as a record.".into(),
                    feasibility: "The history already keeps the fields.".into(),
                    usability: "One button where you already are.".into(),
                },
                level: 2,
                recommendation: RecommendationV1::Approve,
                rationale: "An old request, and the data already exists.".into(),
                conflicts: Vec::new(),
                dependencies: vec![AssessmentDependencyV1 {
                    feature_id: "f-log".into(),
                    direction: DependencyDirectionV1::Waits,
                    confidence: 4,
                    rationale: "The file uses the same columns as the log format.".into(),
                }],
            },
        )
    });
    read.view.step = CreationStep::Assessment;
    read.view.approved_versions = None;
    read.waits_for_review = true;
    spent(read);
}

/// Sextant compared the two plans (`N285`).
fn analysed(read: &mut CreationReading, rule: &str) {
    let Some((_, plan)) = read.view.plan.clone() else {
        return;
    };
    let mut second = plan;
    second.tasks.retain(|task| task.id != "task-3");
    let mut foundation = |number, title: &str, module: &str| {
        let made = plan_task(
            number,
            title,
            PlanTaskKindV1::Foundation,
            module,
            &["criterion-1"],
        );
        second.tasks.push(made);
    };
    foundation(6, "Summary of the history in ikore-core", "ikore-core");
    foundation(
        7,
        "Contract of the page of lanes in ikore-contracts",
        "ikore-contracts",
    );
    foundation(
        8,
        "Migration of the database with the summary table",
        "ikore-core",
    );
    let Some(analysis) = read
        .view
        .architecture
        .as_mut()
        .and_then(|view| view.ruptures.iter_mut().find(|each| each.rule_id == rule))
    else {
        return;
    };
    analysis.state = "review".into();
    analysis.alternative_version = Some(1);
    analysis.alternative = Some(second);
    analysis.alternative_reach = Some(RuptureReachV1 {
        modules: vec!["ikore-core".into(), "ikore-contracts".into()],
        files: (0..7).map(|index| format!("file-{index}")).collect(),
        features: Vec::new(),
        gaps: Vec::new(),
    });
    analysis.comparison = Some(RuptureComparisonV1 {
        current_cost: "Two small tasks first: open the database read-only in the interface, and \
                       check the version of the schema before reading."
            .into(),
        current_risk:
            "A migration of the database can break the Pulsations without a warning, and \
                       other screens may copy the shortcut."
                .into(),
        alternative_cost: "One migration, a new contract and one batch more.".into(),
        alternative_risk: "It opens in about 140 ms, above the goal of 100 ms.".into(),
        recommendation: "I recommend the temporary exception: the goal of 100 ms only comes with \
                         reading straight, and a summary in the core can close it later."
            .into(),
        rationale: "I compared the two. Version 2 stays at about 140 ms; the plan of today stays \
                    at about 60 ms and touches 3 files of one part. With a date, the exception \
                    does not become a rule without you seeing it."
            .into(),
        decision_text:
            "The Pulsations may read the history straight from the database, read-only, \
                        and only in crates/ikore-ui/src/pulsations_v4/. The version of the schema \
                        is checked before reading. Everywhere else, only ikore-core uses rusqlite."
                .into(),
    });
}

// ------------------------------------------------------------------ the acts

pub(crate) fn old_plan(state: &ForgeV4, creation: &str, version: u32) -> Option<FeaturePlanV1> {
    let mut plans = state.demo_plans.iter();
    plans
        .find(|(of, known, _)| of == creation && *known == version)
        .map(|(_, _, plan)| plan.clone())
}

fn next_plan(state: &mut ForgeV4, creation: &str, change: impl FnOnce(&mut FeaturePlanV1)) {
    let read = Rc::make_mut(&mut state.read);
    let Some(read) = read
        .creations
        .iter_mut()
        .find(|read| read.view.id == creation)
    else {
        return;
    };
    let Some((version, plan)) = read.view.plan.clone() else {
        return;
    };
    state
        .demo_plans
        .push((creation.to_owned(), version, plan.clone()));
    let mut next = plan;
    change(&mut next);
    let known: BTreeSet<String> = next.tasks.iter().map(|task| task.id.clone()).collect();
    if let Some(view) = &mut read.view.architecture {
        view.fits.retain(|fit| known.contains(&fit.task_id));
        for task in &next.tasks {
            if !view.fits.iter().any(|fit| fit.task_id == task.id) {
                let module = task.touched_modules.first();
                let module = module.map_or("ikore-core", |unit| unit.name.as_str());
                view.fits.push(fit(&task.id, FitMarkV1::Fits, module));
            }
        }
        let broken: Vec<String> = view
            .fits
            .iter()
            .flat_map(|fit| fit.broken_rules.iter().chain(&fit.to_check).cloned())
            .collect();
        view.ruptures.retain(|each| broken.contains(&each.rule_id));
    }
    read.plan_cards.clear();
    read.view.plan = Some((version + 1, next));
    read.view.plan_versions.push(version + 1);
    read.view.plan_review = Some((version + 1, review()));
    read.view.approved_versions = None;
    read.view.step = CreationStep::Plan;
    read.waits_for_review = true;
}

fn wave_text(wave: Wave) -> &'static str {
    match wave {
        Wave::Current => "current",
        Wave::Next => "next",
        Wave::Horizon => "horizon",
    }
}

/// Plays one act on the demonstration, with the refusals of the core that the screen can meet.
pub(crate) fn play(state: &mut ForgeV4, act: &Act) -> Result<Done, String> {
    let now = state.now();
    let mut done = Done::default();
    // A plan that changes keeps the old version.
    match act {
        Act::AnswerPlan { creation, note, .. } => {
            let notes: Vec<(String, CardDecision)> = state
                .creation(creation)
                .map(|read| {
                    let cards = read.plan_cards.iter();
                    cards
                        .map(|(id, card)| (id.clone(), card.decision))
                        .collect()
                })
                .unwrap_or_default();
            let sent_back: Vec<&String> = notes
                .iter()
                .filter(|(_, decision)| *decision != CardDecision::Accept)
                .map(|(id, _)| id)
                .collect();
            if note.is_none() && sent_back.is_empty() {
                let read = creation_mut(state, creation)?;
                assessed(read);
                return Ok(done);
            }
            let refused: Vec<String> = notes
                .iter()
                .filter(|(_, decision)| *decision == CardDecision::Refuse)
                .map(|(id, _)| id.clone())
                .collect();
            let without_break = note
                .as_ref()
                .is_some_and(|note| note.contains("respects rule"));
            next_plan(state, creation, |plan| {
                plan.tasks.retain(|task| {
                    !refused.contains(&task.id) && !(without_break && task.id == "task-3")
                });
                plan.criteria.retain(|each| !refused.contains(&each.id));
            });
            return Ok(done);
        }
        Act::UsePlan { creation, choice } => {
            let plan = match choice {
                PlanChoice::Alternative { rule_id, .. } => state
                    .creation(creation)
                    .and_then(|read| {
                        let all = super::steps::conflicts(read);
                        all.iter().find(|each| each.rule_id == *rule_id)
                    })
                    .and_then(|analysis| analysis.alternative.clone()),
                PlanChoice::Version(version) => old_plan(state, creation, *version),
            };
            let plan = plan.ok_or("There is no such plan.")?;
            next_plan(state, creation, |next| *next = plan);
            return Ok(done);
        }
        _ => {}
    }
    let number = 19 + state.demo_plans.len() as u64;
    let made = format!("creation-{}", state.read.snapshot.features.len() + 7);
    let read = Rc::make_mut(&mut state.read);
    match act {
        Act::Begin { text: words, .. } | Act::BeginAgain { text: words, .. } => {
            let feature = format!("f-{made}");
            let mut creation = blank(&made, &feature, number, words, text(now));
            ask(&mut creation);
            let title: String = words.chars().take(48).collect();
            let mut writing = Writing {
                read: std::mem::take(read),
                now,
            };
            writing.created(creation, title.trim());
            *read = writing.read;
            if let Act::BeginAgain { feature, .. } = act {
                read.creations
                    .retain(|known| known.view.feature_id != *feature);
                set_state(read, feature, FeatureState::Archived);
            }
            done.creation = Some(made);
            done.feature = Some(feature);
        }
        Act::Answer { text: words, .. } => {
            let Some(creation) = state.journey.creation.clone() else {
                return Err("No creation waits for an answer.".into());
            };
            let creation = one(read, &creation)?;
            if let Some(turn) = creation.talk.last_mut() {
                turn.skipped = words.is_none();
                turn.answer = Some(words.clone().unwrap_or_default());
            }
            if creation.talk.len() < QUESTIONS.len() {
                ask(creation);
            } else {
                planned(creation);
                let id = creation.view.feature_id.clone();
                if let Some(feature) = read.snapshot.features.iter_mut().find(|f| f.id == id) {
                    feature.title = "Export the history as CSV".into();
                }
            }
        }
        Act::Cards {
            creation,
            cards,
            decision,
            note,
            ..
        } => {
            let creation = one(read, creation)?;
            for card in cards {
                creation.plan_cards.insert(
                    card.clone(),
                    CreationCard {
                        decision: *decision,
                        note: note.clone(),
                    },
                );
            }
        }
        Act::Stop { creation } => {
            let creation = one(read, creation)?;
            creation.view.step = CreationStep::Stopped;
            creation.status = "cancelled".into();
            creation.waits_for_review = false;
            creation.question = None;
        }
        Act::FlagAssumption {
            creation,
            assumption,
            flagged,
        } => {
            let creation = one(read, creation)?;
            if *flagged {
                creation.flagged_assumptions.insert(assumption.clone());
            } else {
                creation.flagged_assumptions.remove(assumption);
            }
        }
        Act::FlagCheck {
            creation,
            item,
            flagged,
            answer,
            ..
        } => {
            let creation = one(read, creation)?;
            let flag = (*flagged, answer.clone());
            creation.view.checklist_flags.insert(item.clone(), flag);
        }
        Act::Grade {
            creation, grades, ..
        } => {
            let creation = one(read, creation)?;
            if let Some((_, assessment)) = &mut creation.view.assessment {
                creation
                    .assessed_ice
                    .get_or_insert_with(|| assessment.ice.clone());
                assessment.ice.impact = grades.0;
                assessment.ice.confidence = grades.1;
                assessment.ice.effort = grades.2;
            }
        }
        Act::Approve {
            creation,
            brief,
            plan,
        } => {
            let creation = one(read, creation)?;
            creation.view.approved_versions = Some((*brief, *plan));
            creation.view.step = CreationStep::Dependencies;
            creation.waits_for_review = false;
        }
        Act::Archive {
            feature, creation, ..
        } => {
            if creation.is_some() {
                read.creations
                    .retain(|known| known.view.feature_id != *feature);
            }
            set_state(read, feature, FeatureState::Archived);
        }
        Act::Dependency {
            creation,
            feature,
            direction,
            accept,
        } => {
            let side = match direction {
                DependencyDirectionV1::Waits => "waits",
                DependencyDirectionV1::Frees => "frees",
            };
            one(read, creation)?.dependency_cards.insert(
                format!("{side}:{feature}"),
                CreationCard {
                    decision: if *accept {
                        CardDecision::Accept
                    } else {
                        CardDecision::Refuse
                    },
                    note: None,
                },
            );
        }
        Act::SuggestWave { creation } => {
            let creation = one(read, creation)?;
            creation.view.step = CreationStep::Wave;
            creation.view.wave_suggested = Some("next".into());
            done.by_rule = Some(true);
        }
        Act::ChooseWave { creation, wave } => {
            let creation = one(read, creation)?;
            creation.view.wave = Some(wave_text(*wave).into());
            creation.view.step = CreationStep::Ready;
        }
        Act::Finish { creation, .. } => {
            done.feature = Some(finish(read, creation)?);
        }
        Act::Change {
            creation,
            step,
            note,
            settles,
        } => {
            let creation = one(read, creation)?;
            if let Some(settled) = settles {
                creation.flagged_assumptions.remove(settled);
            }
            if *step == CreationStep::Conversation {
                creation.talk.push(said("What should be different?", note));
            }
            creation.view.step = *step;
            creation.view.approved_versions = None;
            creation.waits_for_review = true;
            if *step == CreationStep::Conversation {
                // Amber took note, and the plan is written again.
                creation.view.step = CreationStep::Plan;
                creation.plan_cards.clear();
            }
        }
        Act::Analyse { creation, rule, .. } => analysed(one(read, creation)?, rule),
        Act::NotAConflict {
            creation,
            rule,
            reason,
            ..
        } => {
            let creation = one(read, creation)?;
            set_rupture(creation, rule, "not_conflict")?;
            creation.ruptures.insert(
                rule.clone(),
                RuptureAnswer {
                    reason: Some(reason.clone()),
                    request: None,
                },
            );
        }
        Act::Break { creation, request } => {
            let creation = one(read, creation)?;
            set_rupture(creation, &request.rule_id, "decided")?;
            let request: ApproveRuptureV1 = (**request).clone();
            creation.ruptures.insert(
                request.rule_id.clone(),
                RuptureAnswer {
                    reason: None,
                    request: Some(request),
                },
            );
        }
        Act::LoadProject { creation, load } => {
            if let Some(view) = &mut one(read, creation)?.view.architecture {
                view.offer_load = false;
                view.load_requested = Some(*load);
            }
        }
        Act::MoreRound { .. } | Act::Resume { .. } => {}
        Act::WithWarnings { creation } | Act::MoreBalance { creation } => {
            let creation = one(read, creation)?;
            creation.pause = None;
            creation.view.pause_reason = None;
            creation.view.budget_tokens += 100_000;
        }
        Act::Place {
            feature,
            wave,
            before,
        } => super::board::place_locally(read, feature, *wave, before.as_deref()),
        Act::Evidence {
            feature, criterion, ..
        } => {
            let known = read.snapshot.features.iter().find(|f| f.id == *feature);
            let asked = known
                .and_then(|f| f.brief.criteria.iter().find(|each| each.id == *criterion))
                .cloned()
                .ok_or("There is no such criterion.")?;
            let title = format!("Evidence: {}", asked.description);
            let mut made = task(
                format!("{criterion}-proof"),
                title,
                TaskKind::Improvement,
                "ready",
                Some(feature),
            );
            made.draft.criteria = vec![asked];
            read.snapshot.tasks.push(made);
        }
        Act::Complete {
            feature, reason, ..
        } => {
            set_state(read, feature, FeatureState::Done);
            read.delivered.insert(
                feature.clone(),
                Delivery {
                    at: text(now),
                    reason: reason.as_ref().map(|(reason, _)| reason.clone()),
                },
            );
        }
        Act::Correct { .. } => {
            return Err(
                "The demonstration does not correct a delivery: use a real project.".into(),
            );
        }
        Act::Implement {
            tasks, entering, ..
        } => {
            for feature in entering {
                super::board::place_locally(read, feature, Some(Wave::Current), None);
            }
            let chosen: BTreeSet<&String> = tasks.iter().map(|(id, _)| id).collect();
            let run = run_id(read, 43);
            let mut features = BTreeSet::new();
            for task in &mut read.snapshot.tasks {
                if chosen.contains(&task.id) {
                    task.state = "queued".into();
                    task.active_pulsation_id.clone_from(&run);
                    features.extend(task.draft.feature_id.clone());
                }
            }
            for feature in features {
                set_state(read, &feature, FeatureState::Executing);
            }
        }
        Act::SetLimit(limit) => read.snapshot.current_wave_limit = *limit,
        Act::Reopen { feature } => set_state(read, feature, FeatureState::Approved),
        Act::AnswerPlan { .. } | Act::UsePlan { .. } => {}
    }
    Ok(done)
}

fn one<'a>(read: &'a mut ForgeReading, id: &str) -> Result<&'a mut CreationReading, String> {
    let mut all = read.creations.iter_mut();
    all.find(|read| read.view.id == id)
        .ok_or_else(|| "No such creation.".to_owned())
}

fn creation_mut<'a>(state: &'a mut ForgeV4, id: &str) -> Result<&'a mut CreationReading, String> {
    one(Rc::make_mut(&mut state.read), id)
}

fn set_state(read: &mut ForgeReading, feature: &str, to: FeatureState) {
    if let Some(known) = read.snapshot.features.iter_mut().find(|f| f.id == feature) {
        known.state = to;
    }
}

fn set_rupture(read: &mut CreationReading, rule: &str, to: &str) -> Result<(), String> {
    let view = read.view.architecture.as_mut();
    view.and_then(|view| view.ruptures.iter_mut().find(|each| each.rule_id == rule))
        .map(|analysis| analysis.state = to.into())
        .ok_or_else(|| "There is no such conflict.".into())
}

/// Ready: the feature and its tasks exist, in the wave that was chosen.
fn finish(read: &mut ForgeReading, id: &str) -> Result<String, String> {
    let place = read
        .creations
        .iter()
        .position(|known| known.view.id == id)
        .ok_or("No such creation.")?;
    let creation = read.creations.remove(place);
    let feature = creation.view.feature_id.clone();
    let wave = match creation.view.wave.as_deref() {
        Some("current") => Wave::Current,
        Some("next") => Wave::Next,
        _ => Wave::Horizon,
    };
    let (_, plan) = creation.view.plan.ok_or("There is no plan yet.")?;
    let (_, brief) = creation.view.brief.ok_or("There is no brief yet.")?;
    let ice = creation.view.assessment.map(|(_, found)| found.ice);
    let first = read.snapshot.tasks.len();
    let mut made = FeatureBrief {
        objective: brief.objective.clone(),
        behavior: brief.behavior,
        criteria: plan
            .criteria
            .iter()
            .map(|each| AcceptanceCriterion {
                id: format!("{feature}-{}", each.id),
                description: each.outcome.clone(),
            })
            .collect(),
        ..Default::default()
    };
    for planned in &plan.tasks {
        let kind = match planned.kind {
            PlanTaskKindV1::Bug => TaskKind::Bug,
            PlanTaskKindV1::Adjustment => TaskKind::Adjustment,
            PlanTaskKindV1::Improvement => TaskKind::Improvement,
            PlanTaskKindV1::Refactor => TaskKind::Refactor,
            PlanTaskKindV1::Feature => TaskKind::Feature,
            PlanTaskKindV1::Foundation => TaskKind::Foundation,
        };
        let id = format!("{feature}-{}", planned.id);
        made.task_bindings.insert(id.clone(), id.clone());
        let links = planned.criterion_links.iter();
        made.task_criterion_links.insert(
            id.clone(),
            links.map(|link| format!("{feature}-{link}")).collect(),
        );
        let work = task(id, planned.title.clone(), kind, "ready", Some(&feature));
        read.snapshot.tasks.push(work);
    }
    debug_assert!(read.snapshot.tasks.len() > first);
    for (key, card) in &creation.dependency_cards {
        if card.decision != CardDecision::Accept {
            continue;
        }
        match key.split_once(':') {
            Some(("waits", other)) => read.snapshot.dependencies.push(link(&feature, other)),
            Some(("frees", other)) => read.snapshot.dependencies.push(link(other, &feature)),
            _ => {}
        }
    }
    if let Some(known) = read.snapshot.features.iter_mut().find(|f| f.id == feature) {
        known.title = brief.title;
        known.state = FeatureState::Planned;
        known.approved_revision = Some(1);
        known.brief = made;
        known.evaluation = FeatureEvaluation {
            impact: ice.as_ref().map(|ice| ice.impact),
            confidence: ice.as_ref().map(|ice| ice.confidence),
            effort: ice.as_ref().map(|ice| ice.effort),
            ..Default::default()
        };
    }
    super::board::place_locally(read, &feature, Some(wave), None);
    Ok(feature)
}

impl AppModel {
    /// Opens the offline demonstration: the project of the prototype, or the one of the gate.
    pub(crate) fn seed_forge_demo(&mut self, large: bool, cx: &mut Context<Self>) {
        self.seed_pulsations_demo(false, cx);
        self.open_forge_v4(cx);
        let now = self.pulsations_v4.now();
        let project = self.open_project_id(cx).unwrap_or_default();
        let state = &mut self.forge_v4;
        state.demo = true;
        state.fixed_now = self.pulsations_v4.fixed_now;
        state.demo_plans.clear();
        state.loaded = false;
        state.place = Place::Deliveries;
        self.take_forge_v4(&project, reading(now, large));
        cx.notify();
    }
}
