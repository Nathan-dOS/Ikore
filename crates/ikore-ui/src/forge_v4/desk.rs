//! What the Forge says of a project, worked out from what the core read: the cards of the board,
//! the tasks and the health of each delivery. No model writes any of it, and nothing here draws.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ikore_core::feature_forge::{
    Feature, FeatureState, TaskEvidence, TaskKind, Wave, WorkTask, is_evidence_task, proof_of,
};
use ikore_core::persistence_service::{CreationReading, ForgeReading, RunHistory, SessionStatus};

use super::steps;
use crate::pulsations_v4::history::{DAY, Ms};

/// A delivered feature stays on the board this long.
const DELIVERED_FOR: Ms = 7 * DAY;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Column {
    Arriving,
    Now,
    Next,
    Later,
    Delivered,
}

impl Column {
    pub(crate) const ALL: [Self; 5] = [
        Self::Arriving,
        Self::Now,
        Self::Next,
        Self::Later,
        Self::Delivered,
    ];
    pub(crate) const WAVES: [Self; 3] = [Self::Now, Self::Next, Self::Later];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Arriving => "arriving",
            Self::Now => "now",
            Self::Next => "next",
            Self::Later => "later",
            Self::Delivered => "delivered",
        }
    }

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Arriving => "Arriving",
            Self::Now => "Now",
            Self::Next => "Next",
            Self::Later => "Later",
            Self::Delivered => "Delivered",
        }
    }

    pub(crate) fn about(self) -> &'static str {
        match self {
            Self::Arriving => "Being created, or approved without a wave.",
            Self::Now => {
                "What is being delivered. Past the limit it warns and lets in, but the \
                          feature only starts when another one leaves."
            }
            Self::Next => "What comes after, with confidence.",
            Self::Later => "Ideas with less certainty.",
            Self::Delivered => {
                "Completed in the last 7 days. A feature only gets here when you \
                                complete it, on its own page."
            }
        }
    }

    pub(crate) fn wave(self) -> Option<Wave> {
        match self {
            Self::Now => Some(Wave::Current),
            Self::Next => Some(Wave::Next),
            Self::Later => Some(Wave::Horizon),
            Self::Arriving | Self::Delivered => None,
        }
    }

    pub(crate) fn of(wave: Option<Wave>) -> Self {
        match wave {
            Some(Wave::Current) => Self::Now,
            Some(Wave::Next) => Self::Next,
            Some(Wave::Horizon) => Self::Later,
            None => Self::Arriving,
        }
    }
}

/// How a feature is, in one or two words (`R60`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CardState {
    Creating,
    Approved,
    Planned,
    Implementing,
    Review,
    Completed,
}

impl CardState {
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Creating => "being created",
            Self::Approved => "approved",
            Self::Planned => "planned",
            Self::Implementing => "implementing",
            Self::Review => "review delivery",
            Self::Completed => "completed",
        }
    }
}

/// The health in words (`R61`): only what is in Now has one, and a creation is stopped or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Health {
    OnTrack,
    WaitsForYou,
    Blocked,
    Failing,
}

impl Health {
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::OnTrack => "on track",
            Self::WaitsForYou => "waits for you",
            Self::Blocked => "blocked",
            Self::Failing => "failing",
        }
    }
}

/// Where the proof of a criterion is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Proof {
    pub(crate) run: Option<String>,
    pub(crate) run_words: Option<String>,
    pub(crate) summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Criterion {
    pub(crate) id: String,
    pub(crate) text: String,
    pub(crate) proof: Option<Proof>,
    /// Its proof was asked for, and the task still waits.
    pub(crate) asked: bool,
}

/// A run that worked on the feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkedRun {
    pub(crate) id: String,
    pub(crate) words: String,
    pub(crate) about: String,
    pub(crate) status: SessionStatus,
    pub(crate) at: Ms,
    /// It made the feature, and did not implement it.
    pub(crate) creation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Creating {
    pub(crate) id: String,
    /// The step it stands at, and which are done.
    pub(crate) step: usize,
    pub(crate) done: [bool; 6],
    pub(crate) conflict: bool,
    /// An agent works on it now; otherwise it waits for the developer.
    pub(crate) working: Option<String>,
    pub(crate) stopped: bool,
    pub(crate) number: u64,
}

/// A feature, as the board shows it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Card {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) summary: String,
    pub(crate) column: Column,
    pub(crate) state: CardState,
    pub(crate) ice: Option<f64>,
    pub(crate) level: u8,
    pub(crate) revision: u64,
    pub(crate) done: usize,
    pub(crate) total: usize,
    pub(crate) criteria: Vec<Criterion>,
    /// Unfinished features it waits for, and unfinished ones that wait for it.
    pub(crate) waits: Vec<(String, String)>,
    pub(crate) frees: Vec<(String, String)>,
    pub(crate) health: Option<Health>,
    /// Who works on it now.
    pub(crate) live: Option<String>,
    pub(crate) runs: Vec<LinkedRun>,
    pub(crate) creating: Option<Creating>,
    /// Begun with the first Forge, before the journey: it goes on where it was made.
    pub(crate) older: bool,
    pub(crate) delivered: Option<(Ms, Option<String>)>,
    /// Delivered more than a week ago: it is not on the board any more.
    pub(crate) past: bool,
}

impl Card {
    pub(crate) fn proven(&self) -> usize {
        self.criteria.iter().filter(|c| c.proof.is_some()).count()
    }

    pub(crate) fn unproven(&self) -> impl Iterator<Item = &Criterion> {
        self.criteria.iter().filter(|c| c.proof.is_none())
    }

    pub(crate) fn part_done(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        self.done as f32 / self.total as f32
    }

    /// A corrective review of a delivery that is still open (ADR-041).
    pub(crate) fn correction(&self) -> Option<&Creating> {
        self.creating
            .as_ref()
            .filter(|creating| self.state != CardState::Creating && !creating.stopped)
    }

    /// Something here waits for the developer.
    pub(crate) fn needs_you(&self) -> bool {
        self.health == Some(Health::WaitsForYou)
            || self
                .creating
                .as_ref()
                .is_some_and(|creating| creating.working.is_none() && !creating.stopped)
    }

    /// Nothing of it runs or waits for a review.
    pub(crate) fn can_archive(&self) -> bool {
        matches!(self.state, CardState::Approved | CardState::Planned)
    }

    pub(crate) fn can_move(&self) -> bool {
        !matches!(self.state, CardState::Creating | CardState::Completed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TaskState {
    Ready,
    Queued,
    Running,
    Done,
}

impl TaskState {
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
        }
    }
}

pub(crate) fn kind_words(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::Bug => "bug",
        TaskKind::Adjustment => "adjustment",
        TaskKind::Improvement => "improvement",
        TaskKind::Refactor => "refactor",
        TaskKind::Feature => "feature",
        TaskKind::Foundation => "foundation",
    }
}

pub(crate) fn level_words(level: u8) -> &'static str {
    match level {
        0 => "Foundation",
        1 => "Domain",
        2 => "Interface",
        _ => "Optimization",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TaskRow {
    pub(crate) id: String,
    pub(crate) revision: u64,
    pub(crate) title: String,
    pub(crate) about: String,
    pub(crate) kind: TaskKind,
    pub(crate) state: TaskState,
    /// Id, title and column of its feature.
    pub(crate) feature: Option<(String, String, Column)>,
    /// What its feature waits for.
    pub(crate) waits: Vec<String>,
    /// Other tasks that come first.
    pub(crate) after: Vec<String>,
    pub(crate) run: Option<String>,
    pub(crate) criteria: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub(crate) enum TaskFilter {
    #[default]
    Open,
    Ready,
    Now,
    Loose,
    Bugs,
    Adjustments,
    Foundation,
    Done,
}

impl TaskFilter {
    pub(crate) const ALL: [Self; 8] = [
        Self::Open,
        Self::Ready,
        Self::Now,
        Self::Loose,
        Self::Bugs,
        Self::Adjustments,
        Self::Foundation,
        Self::Done,
    ];

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Ready => "Ready",
            Self::Now => "From Now",
            Self::Loose => "Loose",
            Self::Bugs => "Bugs",
            Self::Adjustments => "Adjustments",
            Self::Foundation => "Foundation",
            Self::Done => "Done",
        }
    }

    pub(crate) fn keeps(self, task: &TaskRow) -> bool {
        let open = task.state != TaskState::Done;
        match self {
            Self::Open => open,
            Self::Ready => task.state == TaskState::Ready,
            Self::Now => open && matches!(task.feature, Some((_, _, Column::Now))),
            Self::Loose => open && task.feature.is_none(),
            Self::Bugs => open && task.kind == TaskKind::Bug,
            Self::Adjustments => {
                open && matches!(task.kind, TaskKind::Adjustment | TaskKind::Improvement)
            }
            Self::Foundation => {
                open && matches!(task.kind, TaskKind::Foundation | TaskKind::Refactor)
            }
            Self::Done => !open,
        }
    }
}

/// Everything the Forge draws of a project.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Desk {
    /// In the order of the board.
    pub(crate) cards: Vec<Card>,
    /// In the order the work would be done.
    pub(crate) tasks: Vec<TaskRow>,
    pub(crate) limit: usize,
    /// Feature, prerequisite.
    pub(crate) links: Vec<(String, String)>,
}

/// What stops a batch, or nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Batch {
    pub(crate) tasks: usize,
    pub(crate) features: Vec<String>,
    pub(crate) loose: usize,
    pub(crate) trouble: Vec<String>,
    /// Features that are not in Now yet, and fit there.
    pub(crate) entering: Vec<String>,
}

pub(crate) fn ms(text: &str) -> Option<Ms> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.timestamp_millis())
}

pub(crate) fn run_words(run: &RunHistory) -> String {
    format!("{} #{}", run.pipeline_name, run.number)
}

fn live_words(run: &RunHistory) -> Option<String> {
    let working: Vec<&str> = run
        .agents
        .iter()
        .filter(|agent| agent.turns.last().is_some_and(|turn| turn.end_ms.is_none()))
        .map(|agent| agent.name.as_str())
        .collect();
    (run.status == SessionStatus::Running).then(|| {
        if working.is_empty() {
            run_words(run)
        } else {
            working.join(" and ")
        }
    })
}

/// The criteria of a feature with their proofs, judged by the core.
fn criteria_of(
    feature: &Feature,
    tasks: &[&WorkTask],
    evidence: &HashMap<&str, &TaskEvidence>,
    runs: &HashMap<&str, &RunHistory>,
) -> Vec<Criterion> {
    let brief = &feature.brief;
    brief
        .criteria
        .iter()
        .map(|criterion| {
            let proof = proof_of(feature, &criterion.id, tasks, evidence).map(|task| {
                let run = task.completed_pulsation_id.clone();
                Proof {
                    run_words: run
                        .as_deref()
                        .and_then(|id| runs.get(id))
                        .map(|run| run_words(run)),
                    run,
                    summary: evidence
                        .get(task.id.as_str())
                        .map(|found| found.summary.clone())
                        .unwrap_or_default(),
                }
            });
            let asked = tasks.iter().any(|task| {
                task.state != "done"
                    && is_evidence_task(&task.draft, brief)
                    && task.draft.criteria.iter().any(|c| c.id == criterion.id)
            });
            Criterion {
                id: criterion.id.clone(),
                text: criterion.description.clone(),
                asked: proof.is_none() && asked,
                proof,
            }
        })
        .collect()
}

pub(crate) fn creating_of(read: &CreationReading) -> Creating {
    let now = steps::Standing::of(read);
    Creating {
        id: read.view.id.clone(),
        step: now.step,
        done: now.done,
        conflict: steps::open_conflicts(read) > 0,
        working: now.working,
        stopped: now.stopped,
        number: read.number,
    }
}

impl Desk {
    pub(crate) fn of(read: &ForgeReading, now: Ms) -> Self {
        let snapshot = &read.snapshot;
        let runs: HashMap<&str, &RunHistory> =
            read.runs.iter().map(|run| (run.id.as_str(), run)).collect();
        let evidence: HashMap<&str, _> = snapshot
            .integration_evidence
            .iter()
            .map(|found| (found.task_id.as_str(), found))
            .collect();
        let creations: HashMap<&str, &CreationReading> = read
            .creations
            .iter()
            .map(|creation| (creation.view.feature_id.as_str(), creation))
            .collect();
        let by_id: HashMap<&str, &Feature> = snapshot
            .features
            .iter()
            .map(|feature| (feature.id.as_str(), feature))
            .collect();
        let mut by_feature: HashMap<&str, Vec<&WorkTask>> = HashMap::new();
        for task in &snapshot.tasks {
            let Some(id) = task.draft.feature_id.as_deref() else {
                continue;
            };
            let revision = by_id.get(id).and_then(|feature| feature.approved_revision);
            // A task of an older revision only counts when it was delivered.
            if task.state != "superseded"
                && (task.feature_revision == revision || task.state == "done")
            {
                by_feature.entry(id).or_default().push(task);
            }
        }
        let title = |id: &str| {
            by_id
                .get(id)
                .map(|feature| (id.to_owned(), feature.title.clone()))
        };
        let open = |id: &str| {
            by_id.get(id).is_some_and(|feature| {
                !matches!(feature.state, FeatureState::Done | FeatureState::Archived)
            })
        };
        let mut cards: Vec<Card> = Vec::new();
        for feature in &snapshot.features {
            if feature.state == FeatureState::Archived {
                continue;
            }
            let creation = creations.get(feature.id.as_str()).copied();
            let delivered = read
                .delivered
                .get(&feature.id)
                .map(|found| (ms(&found.at).unwrap_or(now), found.reason.clone()));
            let state = match feature.state {
                // A correction leaves the delivered feature as it is, and is made beside it.
                _ if creation.is_some_and(|read| read.correction.is_none()) => CardState::Creating,
                FeatureState::Incubating | FeatureState::InTriage | FeatureState::Archived => {
                    CardState::Creating
                }
                FeatureState::Executing => CardState::Implementing,
                FeatureState::ReadyForReview => CardState::Review,
                FeatureState::Done => CardState::Completed,
                FeatureState::Approved | FeatureState::Planned
                    if feature.wave == Some(Wave::Current) =>
                {
                    CardState::Planned
                }
                FeatureState::Approved | FeatureState::Planned => CardState::Approved,
            };
            // Off the board after a week, and still found by the search or from another screen.
            let mut past = false;
            if state == CardState::Completed
                && delivered
                    .as_ref()
                    .is_some_and(|(at, _)| now - at > DELIVERED_FOR)
            {
                past = true;
            }
            let column = match state {
                CardState::Completed => Column::Delivered,
                CardState::Creating => Column::Arriving,
                _ => Column::of(feature.wave),
            };
            let tasks = by_feature
                .get(feature.id.as_str())
                .map(Vec::as_slice)
                .unwrap_or_default();
            let waits: Vec<(String, String)> = snapshot
                .dependencies
                .iter()
                .filter(|link| link.feature_id == feature.id && open(&link.prerequisite_id))
                .filter_map(|link| title(&link.prerequisite_id))
                .collect();
            let frees = snapshot
                .dependencies
                .iter()
                .filter(|link| link.prerequisite_id == feature.id && open(&link.feature_id))
                .filter_map(|link| title(&link.feature_id))
                .collect();
            let ids: HashSet<&str> = tasks.iter().map(|task| task.id.as_str()).collect();
            let mut linked: Vec<&RunHistory> = read
                .runs
                .iter()
                .filter(|run| {
                    read.created_by.get(&run.id) == Some(&feature.id)
                        || read
                            .run_tasks
                            .get(&run.id)
                            .is_some_and(|of| of.iter().any(|id| ids.contains(id.as_str())))
                })
                .collect();
            linked.sort_by_key(|run| std::cmp::Reverse(run.start_ms));
            let live = linked
                .iter()
                .find(|run| !read.created_by.contains_key(&run.id) && run.end_ms.is_none())
                .and_then(|run| live_words(run));
            // Only the newest run of its tasks says whether it fails now.
            let last = linked
                .iter()
                .find(|run| !read.created_by.contains_key(&run.id));
            let failing = last.is_some_and(|run| run.status == SessionStatus::Failed)
                && state != CardState::Completed
                && state != CardState::Review;
            let stopped_for_you = last.is_some_and(|run| run.status == SessionStatus::NeedsYou);
            let health = match state {
                CardState::Creating | CardState::Completed => None,
                _ if failing => Some(Health::Failing),
                CardState::Review => Some(Health::WaitsForYou),
                CardState::Implementing if stopped_for_you => Some(Health::WaitsForYou),
                CardState::Implementing => Some(Health::OnTrack),
                _ if column != Column::Now => None,
                _ if !waits.is_empty() => Some(Health::Blocked),
                _ => Some(Health::OnTrack),
            };
            let brief = &feature.brief;
            let summary = [&brief.objective, &brief.behavior, &feature.original_idea]
                .into_iter()
                .find(|text| !text.trim().is_empty())
                .cloned()
                .unwrap_or_default();
            cards.push(Card {
                id: feature.id.clone(),
                // Amber gives it a better name than the first words, before Ready writes it.
                title: creation
                    .filter(|_| state == CardState::Creating)
                    .and_then(|read| read.view.brief.as_ref())
                    .map(|(_, brief)| brief.title.trim())
                    .filter(|title| !title.is_empty())
                    .map_or_else(|| feature.title.clone(), str::to_owned),
                summary,
                column,
                state,
                ice: feature.evaluation.score(),
                level: feature.structural_level.min(3),
                revision: feature.revision,
                done: tasks.iter().filter(|task| task.state == "done").count(),
                total: tasks.len(),
                criteria: criteria_of(feature, tasks, &evidence, &runs),
                waits,
                frees,
                health,
                live,
                runs: linked
                    .into_iter()
                    .map(|run| {
                        let creation = read.created_by.contains_key(&run.id);
                        let taken = read.run_tasks.get(&run.id).map_or(0, |of| {
                            of.iter().filter(|id| ids.contains(id.as_str())).count()
                        });
                        LinkedRun {
                            id: run.id.clone(),
                            words: run_words(run),
                            about: if creation {
                                "made this feature".to_owned()
                            } else {
                                crate::needs_you::words::count(taken, "task", "tasks")
                            },
                            status: run.status,
                            at: run.end_ms.unwrap_or(run.start_ms),
                            creation,
                        }
                    })
                    .collect(),
                older: state == CardState::Creating && creation.is_none(),
                creating: creation.map(creating_of),
                delivered,
                past,
            });
        }
        // The board keeps the order of the snapshot; the last delivered comes first.
        cards.sort_by_key(|card| {
            let ago = card.delivered.as_ref().map_or(0, |(at, _)| -at);
            (card.column, ago)
        });
        let tasks = Self::tasks_of(read, &cards, &runs);
        Self {
            cards,
            tasks,
            limit: snapshot.current_wave_limit.max(1) as usize,
            links: snapshot
                .dependencies
                .iter()
                .map(|link| (link.feature_id.clone(), link.prerequisite_id.clone()))
                .collect(),
        }
    }

    fn tasks_of(
        read: &ForgeReading,
        cards: &[Card],
        runs: &HashMap<&str, &RunHistory>,
    ) -> Vec<TaskRow> {
        let places: HashMap<&str, usize> = cards
            .iter()
            .enumerate()
            .map(|(index, card)| (card.id.as_str(), index))
            .collect();
        let states: BTreeMap<&str, &str> = read
            .snapshot
            .tasks
            .iter()
            .map(|task| (task.id.as_str(), task.state.as_str()))
            .collect();
        let titles: HashMap<&str, &str> = read
            .snapshot
            .tasks
            .iter()
            .map(|task| (task.id.as_str(), task.draft.title.as_str()))
            .collect();
        let mut rows: Vec<(usize, usize, TaskRow)> = Vec::new();
        for (index, task) in read.snapshot.tasks.iter().enumerate() {
            if task.state == "superseded" {
                continue;
            }
            let card = match task.draft.feature_id.as_deref() {
                // What belongs to a feature that is not on the board is history.
                Some(id) => match places.get(id).map(|place| &cards[*place]) {
                    Some(card) if !card.past => Some(card),
                    _ => continue,
                },
                None => None,
            };
            if let Some(card) = card
                && card.state == CardState::Creating
            {
                continue;
            }
            let run = task
                .active_pulsation_id
                .as_ref()
                .or(task.completed_pulsation_id.as_ref());
            let state = match task.state.as_str() {
                "done" => TaskState::Done,
                "ready" => TaskState::Ready,
                _ if run
                    .and_then(|id| runs.get(id.as_str()))
                    .is_some_and(|run| run.status == SessionStatus::Running) =>
                {
                    TaskState::Running
                }
                _ => TaskState::Queued,
            };
            // Now, Next, Arriving, Later, Delivered; the loose ones go between.
            let rank = match card.map(|card| card.column) {
                Some(Column::Now) => 0,
                Some(Column::Next) => 1,
                None => 2,
                Some(Column::Arriving) => 3,
                Some(Column::Later) => 4,
                Some(Column::Delivered) => 5,
            };
            let place = card.map_or(0, |card| places[card.id.as_str()]);
            rows.push((
                rank * 100_000 + place,
                index,
                TaskRow {
                    id: task.id.clone(),
                    revision: task.revision,
                    title: task.draft.title.clone(),
                    about: task.draft.description.clone(),
                    kind: task.draft.kind,
                    state,
                    feature: card.map(|card| (card.id.clone(), card.title.clone(), card.column)),
                    waits: card
                        .map(|card| card.waits.iter().map(|(_, title)| title.clone()).collect())
                        .unwrap_or_default(),
                    after: task
                        .draft
                        .dependencies
                        .iter()
                        .filter(|id| {
                            states
                                .get(id.as_str())
                                .is_some_and(|state| *state != "done")
                        })
                        .filter_map(|id| titles.get(id.as_str()).map(|title| (*title).to_owned()))
                        .collect(),
                    run: run.cloned(),
                    criteria: task
                        .draft
                        .criteria
                        .iter()
                        .map(|criterion| criterion.description.clone())
                        .collect(),
                },
            ));
        }
        rows.sort_by_key(|(rank, index, _)| (*rank, *index));
        rows.into_iter().map(|(_, _, row)| row).collect()
    }

    pub(crate) fn card(&self, id: &str) -> Option<&Card> {
        self.cards.iter().find(|card| card.id == id)
    }

    pub(crate) fn task(&self, id: &str) -> Option<&TaskRow> {
        self.tasks.iter().find(|task| task.id == id)
    }

    pub(crate) fn column(&self, column: Column) -> impl Iterator<Item = &Card> {
        self.cards
            .iter()
            .filter(move |card| card.column == column && !card.past)
    }

    pub(crate) fn in_now(&self) -> usize {
        self.column(Column::Now).count()
    }

    /// Features that are not finished.
    pub(crate) fn open_features(&self) -> usize {
        self.cards
            .iter()
            .filter(|card| card.state != CardState::Completed)
            .count()
    }

    pub(crate) fn ready_tasks(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| task.state == TaskState::Ready)
            .count()
    }

    /// The check before a batch starts, the same the core makes (ADR-016): dependencies first,
    /// then the limit of Now.
    pub(crate) fn check(&self, chosen: &BTreeSet<String>) -> Batch {
        let tasks: Vec<&TaskRow> = self
            .tasks
            .iter()
            .filter(|task| chosen.contains(&task.id))
            .collect();
        let mut features: Vec<&Card> = Vec::new();
        for task in &tasks {
            if let Some((id, _, _)) = &task.feature
                && let Some(card) = self.card(id)
                && !features.iter().any(|known| known.id == card.id)
            {
                features.push(card);
            }
        }
        let mut batch = Batch {
            tasks: tasks.len(),
            loose: tasks.iter().filter(|task| task.feature.is_none()).count(),
            features: features.iter().map(|card| card.id.clone()).collect(),
            ..Default::default()
        };
        for card in &features {
            // A prerequisite whose remaining tasks are all in the batch goes first in it.
            let missing: Vec<&str> = card
                .waits
                .iter()
                .filter(|(id, _)| {
                    let left = self.tasks.iter().filter(|task| {
                        task.state != TaskState::Done
                            && task.feature.as_ref().is_some_and(|(of, _, _)| of == id)
                    });
                    let mut left = left.peekable();
                    left.peek().is_none() || left.any(|task| !chosen.contains(&task.id))
                })
                .map(|(_, title)| title.as_str())
                .collect();
            if !missing.is_empty() {
                batch.trouble.push(format!(
                    "{} waits for {}: take its tasks out, or implement what it waits for first.",
                    card.title,
                    missing.join(", ")
                ));
            }
        }
        for task in &tasks {
            let first: Vec<&str> = task
                .after
                .iter()
                .filter(|title| !tasks.iter().any(|other| other.title == **title))
                .map(String::as_str)
                .collect();
            if !first.is_empty() {
                batch.trouble.push(format!(
                    "“{}” comes after “{}”: choose both, or that one first.",
                    task.title,
                    first.join("”, “")
                ));
            }
        }
        let entering: Vec<&Card> = features
            .iter()
            .filter(|card| card.column != Column::Now)
            .copied()
            .collect();
        let room = self.limit.saturating_sub(self.in_now());
        if entering.len() > room {
            let names: Vec<&str> = entering.iter().map(|card| card.title.as_str()).collect();
            batch.trouble.push(format!(
                "Now has {} of {}: {} would have to go in it.",
                self.in_now(),
                self.limit,
                names.join(", ")
            ));
        }
        for card in features.iter().filter(|card| self.past_the_limit(&card.id)) {
            batch.trouble.push(format!(
                "Now has {} of {}: {} starts when another one leaves.",
                self.in_now(),
                self.limit,
                card.title
            ));
        }
        batch.entering = entering.iter().map(|card| card.id.clone()).collect();
        batch
    }

    /// The feature is in Now, but past what Now holds.
    pub(crate) fn past_the_limit(&self, id: &str) -> bool {
        let Some(card) = self.card(id).filter(|card| card.column == Column::Now) else {
            return false;
        };
        let on_the_way =
            |card: &Card| matches!(card.state, CardState::Implementing | CardState::Review);
        if on_the_way(card) {
            return false;
        }
        let mut before = true;
        let ahead = self
            .column(Column::Now)
            .filter(|other| {
                if other.id == id {
                    before = false;
                    return false;
                }
                before || on_the_way(other)
            })
            .count();
        ahead >= self.limit
    }

    /// Everything on the way to a feature and from it.
    pub(crate) fn chain(&self, id: &str) -> HashSet<String> {
        let mut found = HashSet::from([id.to_owned()]);
        for down in [false, true] {
            let mut queue = vec![id.to_owned()];
            while let Some(at) = queue.pop() {
                for (feature, prerequisite) in &self.links {
                    let (from, to) = if down {
                        (prerequisite, feature)
                    } else {
                        (feature, prerequisite)
                    };
                    if *from == at && found.insert(to.clone()) {
                        queue.push(to.clone());
                    }
                }
            }
        }
        found
    }

    /// Whether `feature` waiting for `prerequisite` would close a circle, with links that are not
    /// saved yet.
    pub(crate) fn closes_a_circle(
        &self,
        extra: &[(String, String)],
        feature: &str,
        prerequisite: &str,
    ) -> bool {
        let mut queue = vec![prerequisite.to_owned()];
        let mut seen: HashSet<String> = HashSet::new();
        while let Some(at) = queue.pop() {
            if at == feature {
                return true;
            }
            if !seen.insert(at.clone()) {
                continue;
            }
            queue.extend(
                self.links
                    .iter()
                    .chain(extra)
                    .filter(|(from, _)| *from == at)
                    .map(|(_, to)| to.clone()),
            );
        }
        false
    }

    /// Features and tasks with these words, features first.
    pub(crate) fn search(&self, query: &str) -> Vec<Found> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let has = |text: &str| text.to_lowercase().contains(&query);
        let mut found: Vec<Found> = self
            .cards
            .iter()
            .filter(|card| has(&card.title))
            .map(|card| Found::Feature(card.id.clone()))
            .collect();
        found.extend(
            self.tasks
                .iter()
                .filter(|task| has(&task.title))
                .map(|task| Found::Task(task.id.clone())),
        );
        found
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    Feature(String),
    Task(String),
}

/// The value of the ICE, as every screen writes it.
pub(crate) fn ice_words(ice: f64) -> String {
    format!("{ice:.1}")
}

#[cfg(test)]
mod tests {
    use ikore_core::persistence_service::CreationStep;

    use super::*;
    use crate::forge_v4::demo::{self, REPLAY, ZOOM};

    const NOW: Ms = 1_798_000_000_000;

    fn desk(read: &ForgeReading) -> Desk {
        Desk::of(read, NOW)
    }

    #[test]
    fn a_card_says_what_the_core_read() {
        let read = demo::reading(NOW, false);
        let desk = desk(&read);
        let replay = desk.card(REPLAY).unwrap();
        assert_eq!((replay.done, replay.total, replay.proven()), (3, 7, 2));
        assert_eq!(replay.health, Some(Health::OnTrack));
        let zoom = desk.card(ZOOM).unwrap();
        assert!(zoom.needs_you() && zoom.health == Some(Health::WaitsForYou));
        assert_eq!(zoom.frees[0].0, "f-shortcuts");
        let quota = desk.card("f-quota").unwrap();
        assert_eq!(quota.health, Some(Health::Blocked), "`R61`");
        // Out of Now there is no health: nothing is late there.
        assert_eq!(desk.card("f-log").unwrap().health, None);
        let creating = desk.card("f-notices").unwrap();
        assert_eq!(creating.column, Column::Arriving);
        assert!(creating.needs_you() && !creating.older && !creating.can_move());
        assert_eq!((desk.in_now(), desk.limit), (3, 3));
    }

    #[test]
    fn a_criterion_is_proven_by_every_task_that_delivers_it() {
        let mut read = demo::reading(NOW, false);
        let proven = |read: &ForgeReading| desk(read).card(ZOOM).unwrap().proven();
        assert_eq!(proven(&read), 3);
        // Another task of the plan delivers the first criterion too, and has no evidence.
        let feature = read.snapshot.features.iter_mut().find(|f| f.id == ZOOM);
        let links = &mut feature.unwrap().brief.task_criterion_links;
        links.insert(format!("{ZOOM}-t5"), vec![format!("{ZOOM}-0")]);
        assert_eq!(proven(&read), 2);
        // Planned before those links: a proof of the whole, or none.
        let feature = read.snapshot.features.iter_mut().find(|f| f.id == ZOOM);
        feature.unwrap().brief.task_criterion_links.clear();
        assert_eq!(proven(&read), 0);
    }

    #[test]
    fn a_delivered_feature_leaves_the_board_after_a_week() {
        let mut read = demo::reading(NOW, false);
        assert_eq!(desk(&read).column(Column::Delivered).count(), 2);
        let delivered = read.delivered.get_mut("f-logs-v4").unwrap();
        delivered.at = "2026-01-01T00:00:00Z".into();
        let after = desk(&read);
        assert_eq!(after.column(Column::Delivered).count(), 1);
        assert!(after.card("f-logs-v4").unwrap().past, "still found by name");
        // Its tasks go with it: they are history.
        assert!(after.tasks.iter().all(|task| {
            task.feature
                .as_ref()
                .is_none_or(|(id, _, _)| id != "f-logs-v4")
        }));
    }

    #[test]
    fn a_batch_takes_what_comes_first_or_says_it() {
        let read = demo::reading(NOW, false);
        let desk = desk(&read);
        let choose =
            |ids: &[&str]| -> BTreeSet<String> { ids.iter().map(|id| (*id).to_owned()).collect() };
        assert!(desk.check(&choose(&["loose:0"])).trouble.is_empty());
        let alone = desk.check(&choose(&["f-quota-t0"]));
        assert!(
            alone.trouble[0].contains("waits for Log format"),
            "{alone:?}"
        );
        // With everything it waits for in the same batch, only the room of Now is missing.
        let mut whole = choose(&["f-quota-t0"]);
        whole.extend((0..4).map(|index| format!("f-log-t{index}")));
        let together = desk.check(&whole);
        assert_eq!(together.trouble.len(), 1, "{together:?}");
        assert!(together.trouble[0].contains("Now has 3 of 3"));
        assert_eq!(together.entering, ["f-log"]);
    }

    #[test]
    fn a_circle_is_never_closed_and_a_chain_is_the_whole_way() {
        let read = demo::reading(NOW, false);
        let desk = desk(&read);
        assert!(desk.closes_a_circle(&[], "f-log", "f-quota"));
        assert!(!desk.closes_a_circle(&[], "f-themes", "f-quota"));
        let extra = [("f-log".to_owned(), "f-wiki".to_owned())];
        assert!(desk.closes_a_circle(&extra, "f-nebula", "f-quota"));
        let chain = desk.chain("f-nebula");
        assert!(chain.contains("f-wiki") && !chain.contains("f-log"));
    }

    #[test]
    fn a_creation_stands_at_its_step_and_says_who_works() {
        let mut read = demo::reading(NOW, false);
        let creation = &mut read.creations[1];
        let standing = steps::Standing::of(creation);
        assert_eq!(standing.step, steps::ASSESSMENT);
        assert_eq!(standing.words(), "waits for you");
        creation.waits_for_review = false;
        creation.view.step = CreationStep::Plan;
        creation.agents[1].status = "running".into();
        let standing = steps::Standing::of(creation);
        assert_eq!(standing.words(), "Compass is working");
        assert_eq!(standing.done, [true, false, false, false, false, false]);
        creation.view.pause_reason = Some("budget".into());
        assert_eq!(
            steps::Standing::of(creation).halt,
            Some(steps::Halt::Balance)
        );
        // The app closed while Compass worked: nobody works, and the way on is to resume.
        creation.view.pause_reason = None;
        creation.status = "interrupted".into();
        let standing = steps::Standing::of(creation);
        assert_eq!(
            (standing.halt, standing.working),
            (Some(steps::Halt::Interrupted), None)
        );
        creation.view.step = CreationStep::Stopped;
        assert!(steps::Standing::of(creation).stopped);
        assert!(!steps::missing(creation).is_empty());
    }

    #[test]
    fn the_large_project_is_the_one_of_the_gate() {
        let read = demo::reading(NOW, true);
        assert_eq!(read.snapshot.features.len(), 63);
        assert_eq!(read.snapshot.tasks.len(), 433);
        let desk = desk(&read);
        // What is not on the board is only what was delivered long ago.
        assert_eq!(desk.cards.len(), 63);
        let layout = crate::forge_v4::map::layout(&desk, 900.0);
        for (index, (_, a)) in layout.spots.iter().enumerate() {
            assert!(a.x + a.w <= layout.width && a.y + a.h <= layout.height);
            for (_, b) in &layout.spots[index + 1..] {
                let apart =
                    a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                assert!(apart, "two features in the same place");
            }
        }
    }
}
